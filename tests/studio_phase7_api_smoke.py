"""Exercise Studio telemetry, retry/error routing, templates, and workflow export/import."""

import json
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary


def call(base, path, *, method="GET", payload=None, status=200):
    body = None if payload is None else json.dumps(payload).encode()
    headers = {"Content-Type": "application/json"} if body is not None else {}
    try:
        response = urlopen(Request(base + path, body, headers, method=method), timeout=8)
    except HTTPError as error:
        response = error
    with response:
        raw = response.read()
        assert response.status == status, (path, response.status, status, raw)
        if not raw or response.headers.get_content_type() != "application/json":
            return raw
        return json.loads(raw)


def wait_run(base, run_id):
    for _ in range(120):
        view = call(base, f"/api/runs/{run_id}")
        if view["state"] in {"succeeded", "dead_letter", "cancelled"}:
            return view
        time.sleep(0.05)
    raise AssertionError(f"run {run_id} did not finish")


def main():
    binary = test_binary()
    with TemporaryDirectory() as directory:
        with launch(binary, Path(directory) / "phase7.sqlite") as base:
            templates = call(base, "/api/workflow-templates")
            ids = {item["id"] for item in templates}
            assert "hybrid-standard-abliterated-router" in ids
            assert "autonomous-research-routine" in ids
            assert "resilient-subworkflow-pipeline" in ids
            created = call(
                base,
                "/api/workflow-templates/hybrid-standard-abliterated-router/instantiate",
                method="POST",
                status=201,
                payload={},
            )
            workflow_id = created["workflow"]["workflow"]["id"]
            assert created["workflow"]["workflow"]["schema_version"] == 12

            call(
                base,
                "/api/mcp-connectors",
                method="POST",
                status=201,
                payload={
                    "id": "offline",
                    "name": "Offline",
                    "transport": "http",
                    "endpoint": "http://127.0.0.1:9/mcp",
                    "api_key_env": "MCP_API_KEY",
                    "enabled": False,
                },
            )
            call(
                base,
                "/api/workflows",
                method="POST",
                status=201,
                payload={
                    "workflow": {
                        "schema_version": 12,
                        "id": "route-flow",
                        "name": "Route flow",
                        "permission_mode": "full_access",
                        "nodes": [
                            {"id": "start", "kind": "manual"},
                            {
                                "id": "tool",
                                "kind": "mcp_tool",
                                "mcp_tool": {"connector_id": "offline"},
                                "retry": {"max_retries": 1, "backoff_ms": 0},
                                "on_error": "route_error",
                            },
                            {"id": "ok", "kind": "set", "fields": {"lane": "main"}},
                            {"id": "recover", "kind": "set", "fields": {"lane": "error"}},
                        ],
                        "edges": [
                            {"from": "start", "from_port": "main", "to": "tool", "to_port": "main"},
                            {"from": "tool", "from_port": "main", "to": "ok", "to_port": "main"},
                            {"from": "tool", "from_port": "error", "to": "recover", "to_port": "main"},
                        ],
                    },
                    "expected_revision": None,
                },
            )
            queued = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={"workflow_id": "route-flow", "input": {}},
            )
            view = wait_run(base, queued["run_id"])
            assert view["state"] == "succeeded", view
            telemetry = call(base, f"/api/runs/{queued['run_id']}/telemetry")
            tool = next(node for node in telemetry["nodes"] if node["node_id"] == "tool")
            assert tool["status"] == "error"
            assert tool["routed_port"] == "error"
            assert tool["retry_count"] >= 1
            skipped = next(node for node in telemetry["nodes"] if node["node_id"] == "ok")
            assert skipped["status"] == "skipped"
            encoded = json.dumps(telemetry)
            assert "sk-" not in encoded

            bundle = call(base, f"/api/workflows/{workflow_id}/export")
            assert bundle["format"] == "reddington.workflow"
            imported = call(
                base,
                "/api/workflows/import",
                method="POST",
                status=201,
                payload={"bundle": bundle, "workflow_id": "imported-hybrid"},
            )
            assert imported["workflow"]["id"] == "imported-hybrid"
            leaky = json.loads(json.dumps(bundle))
            leaky["workflow"]["name"] = "sk-secret"
            call(
                base,
                "/api/workflows/import",
                method="POST",
                status=400,
                payload={"bundle": leaky, "workflow_id": "leaky"},
            )
    print(json.dumps({"studio_phase7_api": "passed"}))


if __name__ == "__main__":
    main()
