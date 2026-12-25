"""Exercise HTTP/transform nodes, workspace variables, and secret env-var status."""

import json
import os
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

WORKSPACE = "phase14-lab"
TOKEN = "phase14-http-token-value"


def scoped(path, workspace_id=WORKSPACE):
    join = "&" if "?" in path else "?"
    return f"{path}{join}workspace_id={workspace_id}"


def call(base, path, *, method="GET", payload=None, status=200, timeout=12):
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
        if not raw or response.headers.get_content_type() != "application/json":
            return raw
        return json.loads(raw)


def assert_secret_hygiene(payload):
    encoded = json.dumps(payload)
    assert "sk-" not in encoded, encoded
    assert "api_key=" not in encoded.lower(), encoded
    assert "Bearer " not in encoded, encoded
    assert TOKEN not in encoded, encoded
    assert '"api_key"' not in encoded, encoded


class MockHandler(BaseHTTPRequestHandler):
    hits = []

    def log_message(self, format, *args):
        return

    def _record(self):
        length = int(self.headers.get("Content-Length", "0"))
        raw = self.rfile.read(length) if length else b""
        MockHandler.hits.append(
            {
                "method": self.command,
                "path": self.path,
                "authorization": self.headers.get("Authorization"),
                "body": raw.decode() if raw else "",
            }
        )
        payload = {
            "ok": True,
            "method": self.command,
            "path": self.path,
            "items": [
                {"name": "keep", "ok": True},
                {"name": "drop", "ok": False},
            ],
        }
        encoded = json.dumps(payload).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(encoded)))
        self.end_headers()
        self.wfile.write(encoded)

    def do_GET(self):
        self._record()

    def do_POST(self):
        self._record()


def start_mock():
    server = ThreadingHTTPServer(("127.0.0.1", 0), MockHandler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    host, port = server.server_address
    return server, f"http://{host}:{port}"


def wait_run(base, run_id, wanted, timeout=8):
    deadline = time.time() + timeout
    run = None
    while time.time() < deadline:
        run = call(base, f"/api/runs/{run_id}")
        if run["state"] in wanted:
            return run
        time.sleep(0.05)
    raise AssertionError(run)


def http_workflow(workflow_id, mock_base, *, method="GET", mode="full_access", auth=None):
    node = {
        "id": "fetch",
        "kind": "http",
        "http": {
            "method": method,
            "url": "{{vars.API_BASE}}/status",
            "headers": {"Accept": "application/json"},
            "timeout_ms": 5000,
            "allow_private_hosts": True,
        },
    }
    if method != "GET":
        node["http"]["body_json"] = {"task": "{{input.task}}"}
    if auth:
        node["http"]["auth_env_var"] = auth
    return {
        "schema_version": 14,
        "id": workflow_id,
        "name": workflow_id,
        "permission_mode": mode,
        "nodes": [{"id": "start", "kind": "manual"}, node],
        "edges": [{"from": "start", "from_port": "main", "to": "fetch", "to_port": "main"}],
    }


def chain_workflow():
    return {
        "schema_version": 14,
        "id": "phase14-chain",
        "name": "Phase 14 chain",
        "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "manual"},
            {
                "id": "fetch",
                "kind": "http",
                "http": {
                    "method": "GET",
                    "url": "{{vars.API_BASE}}/items",
                    "timeout_ms": 5000,
                    "allow_private_hosts": True,
                },
            },
            {
                "id": "pick",
                "kind": "transform",
                "transform": {"operation": "pick", "keys": ["body_json_or_text", "status"]},
            },
            {
                "id": "rename",
                "kind": "transform",
                "transform": {"operation": "rename", "mapping": {"status": "code"}},
            },
            {
                "id": "shape",
                "kind": "transform",
                "transform": {
                    "operation": "template",
                    "template": '{"label":"{{vars.API_BASE}}","code":"{{input.code}}"}',
                },
            },
            {
                "id": "filter",
                "kind": "transform",
                "transform": {
                    "operation": "filter_array",
                    "array_path": ["body_json_or_text", "items"],
                    "field": "ok",
                    "matcher": "equals",
                    "value": True,
                    "output_field": "kept",
                },
            },
            {
                "id": "store",
                "kind": "memory",
                "memory": {
                    "operation": "write",
                    "namespace": "studio",
                    "key": "phase14",
                    "value_path": ["kept"],
                    "scope": "workspace",
                },
            },
        ],
        "edges": [
            {"from": "start", "from_port": "main", "to": "fetch", "to_port": "main"},
            {"from": "fetch", "from_port": "main", "to": "pick", "to_port": "main"},
            {"from": "pick", "from_port": "main", "to": "rename", "to_port": "main"},
            {"from": "rename", "from_port": "main", "to": "shape", "to_port": "main"},
            {"from": "shape", "from_port": "main", "to": "filter", "to_port": "main"},
            {"from": "filter", "from_port": "main", "to": "store", "to_port": "main"},
        ],
    }


def main():
    binary = test_binary()
    mock, mock_base = start_mock()
    os.environ["PHASE14_HTTP_TOKEN"] = TOKEN
    try:
        with TemporaryDirectory() as directory:
            with launch(binary, Path(directory) / "phase14.sqlite") as base:
                call(
                    base,
                    "/api/workspaces",
                    method="POST",
                    status=201,
                    payload={"id": WORKSPACE, "name": "Phase 14 lab"},
                )
                created = call(
                    base,
                    scoped("/api/variables"),
                    method="POST",
                    status=201,
                    payload={
                        "id": "api-base",
                        "key": "API_BASE",
                        "value": mock_base,
                        "description": "Mock HTTP origin",
                    },
                )
                assert created["key"] == "API_BASE"
                listed = call(base, scoped("/api/variables"))
                assert any(item["id"] == "api-base" for item in listed)
                updated = call(
                    base,
                    scoped("/api/variables/api-base"),
                    method="PUT",
                    payload={
                        "key": "API_BASE",
                        "value": mock_base,
                        "description": "Updated mock origin",
                    },
                )
                assert updated["description"] == "Updated mock origin"
                rejected = call(
                    base,
                    scoped("/api/variables"),
                    method="POST",
                    status=400,
                    payload={
                        "id": "bad-secret",
                        "key": "OPENAI_API_KEY",
                        "value": "sk-live-not-allowed",
                        "description": "should fail",
                    },
                )
                assert_secret_hygiene(rejected)

                plan_workflow = http_workflow(
                    "phase14-plan", mock_base, mode="full_access", auth="PHASE14_HTTP_TOKEN"
                )
                plan_workflow["nodes"][1]["permission_mode"] = "plan"
                call(
                    base,
                    scoped("/api/workflows"),
                    method="POST",
                    status=201,
                    payload={"workflow": plan_workflow, "expected_revision": None},
                )
                MockHandler.hits.clear()
                planned = call(
                    base,
                    "/api/runs",
                    method="POST",
                    status=202,
                    payload={"workflow_id": "phase14-plan", "input": {"task": "preview"}},
                )
                plan_run = wait_run(base, planned["run_id"], {"succeeded"})
                fetch = next(step for step in plan_run["steps"] if step["node_id"] == "fetch")
                assert fetch["output"]["planned"] is True
                assert fetch["output"]["method"] == "GET"
                assert mock_base in fetch["output"]["url"]
                assert MockHandler.hits == []
                assert_secret_hygiene(plan_run)
                preview = call(
                    base,
                    "/api/workflows/phase14-plan/plan",
                    method="POST",
                    payload={},
                )
                assert preview["dry_run"] is True
                assert MockHandler.hits == []

                call(
                    base,
                    scoped("/api/workflows"),
                    method="POST",
                    status=201,
                    payload={
                        "workflow": http_workflow(
                            "phase14-manual", mock_base, method="POST", mode="manual"
                        ),
                        "expected_revision": None,
                    },
                )
                queued = call(
                    base,
                    "/api/runs",
                    method="POST",
                    status=202,
                    payload={"workflow_id": "phase14-manual", "input": {"task": "mutate"}},
                )
                waiting = None
                deadline = time.time() + 8
                while time.time() < deadline:
                    waiting = call(base, f"/api/runs/{queued['run_id']}")
                    states = {step["node_id"]: step["state"] for step in waiting["steps"]}
                    if states.get("fetch") == "awaiting_approval":
                        break
                    time.sleep(0.05)
                else:
                    raise AssertionError(waiting)
                assert MockHandler.hits == []
                call(
                    base,
                    f"/api/runs/{queued['run_id']}/steps/fetch/permission-approval",
                    method="POST",
                    payload={},
                )
                approved = wait_run(base, queued["run_id"], {"succeeded"})
                assert approved["state"] == "succeeded"
                assert any(hit["method"] == "POST" for hit in MockHandler.hits)

                MockHandler.hits.clear()
                call(
                    base,
                    scoped("/api/workflows"),
                    method="POST",
                    status=201,
                    payload={
                        "workflow": http_workflow(
                            "phase14-live",
                            mock_base,
                            method="GET",
                            mode="full_access",
                            auth="PHASE14_HTTP_TOKEN",
                        ),
                        "expected_revision": None,
                    },
                )
                live = call(
                    base,
                    "/api/runs",
                    method="POST",
                    status=202,
                    payload={"workflow_id": "phase14-live", "input": {}},
                )
                live_run = wait_run(base, live["run_id"], {"succeeded"})
                output = next(step for step in live_run["steps"] if step["node_id"] == "fetch")[
                    "output"
                ]
                assert output["status"] == 200
                assert output["ok"] is True
                assert "duration_ms" in output
                assert MockHandler.hits[-1]["authorization"] == f"Bearer {TOKEN}"
                assert_secret_hygiene(live_run)
                telemetry = call(base, f"/api/runs/{live['run_id']}/telemetry")
                assert_secret_hygiene(telemetry)

                hygiene = call(
                    base,
                    scoped("/api/workflows"),
                    method="POST",
                    status=400,
                    payload={
                        "workflow": {
                            "schema_version": 14,
                            "id": "phase14-secret",
                            "name": "secret",
                            "nodes": [
                                {"id": "start", "kind": "manual"},
                                {
                                    "id": "fetch",
                                    "kind": "http",
                                    "http": {
                                        "method": "GET",
                                        "url": mock_base,
                                        "headers": {"Authorization": "Bearer raw-token"},
                                        "allow_private_hosts": True,
                                    },
                                },
                            ],
                            "edges": [
                                {
                                    "from": "start",
                                    "from_port": "main",
                                    "to": "fetch",
                                    "to_port": "main",
                                }
                            ],
                        },
                        "expected_revision": None,
                    },
                )
                assert_secret_hygiene(hygiene)

                env_status = call(base, scoped("/api/variables/env-status"))
                token_row = next(item for item in env_status if item["name"] == "PHASE14_HTTP_TOKEN")
                assert token_row["is_set"] is True
                assert "value" not in token_row
                assert_secret_hygiene(env_status)

                call(
                    base,
                    scoped("/api/workflows"),
                    method="POST",
                    status=201,
                    payload={"workflow": chain_workflow(), "expected_revision": None},
                )
                chained = call(
                    base,
                    "/api/runs",
                    method="POST",
                    status=202,
                    payload={"workflow_id": "phase14-chain", "input": {}},
                )
                chain_run = wait_run(base, chained["run_id"], {"succeeded"})
                store = next(step for step in chain_run["steps"] if step["node_id"] == "store")
                assert store["state"] == "succeeded"
                kept = next(step for step in chain_run["steps"] if step["node_id"] == "filter")[
                    "output"
                ]["kept"]
                assert len(kept) == 1 and kept[0]["name"] == "keep"
                assert_secret_hygiene(chain_run)

                call(base, scoped("/api/variables/api-base"), method="DELETE", status=204)
    finally:
        mock.shutdown()
        os.environ.pop("PHASE14_HTTP_TOKEN", None)
    print(json.dumps({"studio_phase14_api": "passed"}))


if __name__ == "__main__":
    main()
