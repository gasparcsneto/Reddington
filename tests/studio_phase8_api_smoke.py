"""Exercise Studio SSE streaming, approvals inbox, and workspace scoping."""

import http.client
import json
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.parse import urlparse
from urllib.request import Request, urlopen

from server_harness import launch, test_binary


def call(base, path, *, method="GET", payload=None, status=200, headers=None):
    body = None if payload is None else json.dumps(payload).encode()
    request_headers = {"Content-Type": "application/json"} if body is not None else {}
    if headers:
        request_headers.update(headers)
    try:
        response = urlopen(Request(base + path, body, request_headers, method=method), timeout=8)
    except HTTPError as error:
        response = error
    with response:
        raw = response.read()
        assert response.status == status, (path, response.status, status, raw)
        if not raw or response.headers.get_content_type() != "application/json":
            return raw
        return json.loads(raw)


def read_sse(base, path, limit=12, timeout=6):
    parsed = urlparse(base)
    conn = http.client.HTTPConnection(parsed.hostname, parsed.port, timeout=timeout)
    conn.request("GET", path, headers={"Accept": "text/event-stream"})
    response = conn.getresponse()
    assert response.status == 200, response.status
    events = []
    deadline = time.time() + timeout
    try:
        while time.time() < deadline and len(events) < limit:
            line = response.fp.readline()
            if not line:
                break
            if line.startswith(b"data: "):
                data = json.loads(line[6:])
                events.append(data)
                if data.get("type") in {"approval_required", "run_completed"}:
                    return events
    except TimeoutError:
        return events
    finally:
        conn.close()
    return events


def wait_gate(base, run_id, node_id):
    for _ in range(80):
        view = call(base, f"/api/runs/{run_id}")
        states = {step["node_id"]: step["state"] for step in view["steps"]}
        if states.get(node_id) == "awaiting_approval":
            return view
        time.sleep(0.05)
    raise AssertionError(f"run {run_id} did not reach approval gate")


def wait_run(base, run_id):
    for _ in range(120):
        view = call(base, f"/api/runs/{run_id}")
        if view["state"] in {"succeeded", "dead_letter", "cancelled"}:
            return view
        time.sleep(0.05)
    raise AssertionError(f"run {run_id} did not finish")


def memory_workflow(workflow_id, mode):
    return {
        "schema_version": 12,
        "id": workflow_id,
        "name": "Approval memory",
        "permission_mode": mode,
        "nodes": [
            {"id": "start", "kind": "manual"},
            {
                "id": "store",
                "kind": "memory",
                "memory": {
                    "operation": "write",
                    "namespace": "studio",
                    "key": "note",
                    "value": "remembered",
                    "scope": "workspace",
                },
            },
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "store", "to_port": "main"}],
    }


def main():
    binary = test_binary()
    with TemporaryDirectory() as directory:
        with launch(binary, Path(directory) / "phase8.sqlite") as base:
            workspaces = call(base, "/api/workspaces")
            assert workspaces[0]["id"] == "default"
            created = call(
                base,
                "/api/workspaces",
                method="POST",
                status=201,
                payload={
                    "id": "research",
                    "name": "Research",
                    "description": "Isolated room",
                    "default_permission_mode": "manual",
                },
            )
            assert created["id"] == "research"

            call(
                base,
                "/api/workflows?workspace_id=research",
                method="POST",
                status=201,
                payload={"workflow": memory_workflow("room-gate", "manual"), "expected_revision": None},
            )
            default_list = call(base, "/api/workflows")
            research_list = call(base, "/api/workflows?workspace_id=research")
            assert all(item["id"] != "room-gate" for item in default_list)
            assert any(item["id"] == "room-gate" for item in research_list)

            queued = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={"workflow_id": "room-gate", "input": {"text": "hello"}},
            )
            wait_gate(base, queued["run_id"], "store")
            events = read_sse(base, f"/api/runs/{queued['run_id']}/events")
            encoded = json.dumps(events)
            assert "sk-" not in encoded
            assert "Bearer " not in encoded
            assert any(event.get("type") == "approval_required" for event in events)
            pending = call(base, "/api/approvals?workspace_id=research&state=pending")
            assert pending[0]["node_id"] == "store"
            approved = call(
                base,
                f"/api/approvals/{queued['run_id']}/store/approve",
                method="POST",
                payload={"note": "resume"},
            )
            assert approved["state"] == "approved"
            finished = wait_run(base, queued["run_id"])
            assert finished["state"] == "succeeded"

            call(
                base,
                "/api/workflows?workspace_id=research",
                method="POST",
                status=201,
                payload={"workflow": memory_workflow("room-deny", "auto"), "expected_revision": None},
            )
            denied_run = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={"workflow_id": "room-deny", "input": {"text": "hello"}},
            )
            wait_gate(base, denied_run["run_id"], "store")
            denied = call(
                base,
                f"/api/approvals/{denied_run['run_id']}/store/deny",
                method="POST",
                payload={"note": "stop"},
            )
            assert denied["state"] == "denied"
            halted = wait_run(base, denied_run["run_id"])
            assert halted["state"] == "dead_letter"
    print(json.dumps({"studio_phase8_api": "passed"}))


if __name__ == "__main__":
    main()
