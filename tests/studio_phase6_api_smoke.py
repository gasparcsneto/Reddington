"""Exercise Studio skills, MCP connectors, switch, and subworkflow endpoints."""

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
        response = urlopen(Request(base + path, body, headers, method=method), timeout=5)
    except HTTPError as error:
        response = error
    with response:
        raw = response.read()
        assert response.status == status, (path, response.status, status, raw)
        if not raw or response.headers.get_content_type() != "application/json":
            return raw
        return json.loads(raw)


def wait_run(base, run_id):
    for _ in range(80):
        view = call(base, f"/api/runs/{run_id}")
        if view["state"] in {"succeeded", "dead_letter", "cancelled"}:
            return view
        time.sleep(0.05)
    raise AssertionError(f"run {run_id} did not finish")


def main():
    binary = test_binary()
    with TemporaryDirectory() as directory:
        with launch(binary, Path(directory) / "phase6.sqlite") as base:
            skill = call(
                base,
                "/api/studio-skills",
                method="POST",
                status=201,
                payload={
                    "id": "brief",
                    "name": "Brief writer",
                    "description": "Write a short brief.",
                    "prompt_template": "Write a concise brief from the workflow input.",
                    "tags": ["studio"],
                    "preferred_model_class": "standard",
                    "allowed_tool_ids": ["files"],
                    "enabled": True,
                },
            )
            assert skill["id"] == "brief"
            listed = call(base, "/api/studio-skills?q=brief")
            assert listed[0]["id"] == "brief"
            call(base, "/api/studio-skills/brief/disable", method="POST")
            call(
                base,
                "/api/studio-skills",
                method="POST",
                status=400,
                payload={
                    "id": "leaky",
                    "name": "Leaky",
                    "prompt_template": "Use sk-secret",
                    "enabled": True,
                },
            )

            connector = call(
                base,
                "/api/mcp-connectors",
                method="POST",
                status=201,
                payload={
                    "id": "files",
                    "name": "Local files",
                    "transport": "http",
                    "endpoint": "http://127.0.0.1:3100/mcp",
                    "api_key_env": "MCP_API_KEY",
                    "enabled": True,
                },
            )
            encoded = json.dumps(connector)
            assert "MCP_API_KEY" in encoded
            assert "sk-secret" not in encoded
            checked = call(base, "/api/mcp-connectors/files/check", method="POST")
            assert "issues" in checked
            assert "sk-secret" not in json.dumps(checked)

            child = call(
                base,
                "/api/workflows",
                method="POST",
                status=201,
                payload={
                    "workflow": {
                        "schema_version": 1,
                        "id": "child-flow",
                        "name": "Child",
                        "nodes": [
                            {"id": "start", "kind": "manual"},
                            {"id": "mark", "kind": "set", "fields": {"nested": True}},
                        ],
                        "edges": [{"from": "start", "to": "mark"}],
                    }
                },
            )
            assert child["revision"] == 1
            parent = call(
                base,
                "/api/workflows",
                method="POST",
                status=201,
                payload={
                    "workflow": {
                        "schema_version": 11,
                        "id": "parent-flow",
                        "name": "Parent",
                        "permission_mode": "full_access",
                        "nodes": [
                            {"id": "start", "kind": "manual"},
                            {
                                "id": "gate",
                                "kind": "switch",
                                "switch": {
                                    "rules": [
                                        {
                                            "branch": "nested",
                                            "path": ["task"],
                                            "op": "equals",
                                            "value": "nested",
                                        }
                                    ],
                                    "default_branch": "plain",
                                },
                            },
                            {
                                "id": "call",
                                "kind": "subworkflow",
                                "subworkflow": {"workflow_id": "child-flow", "max_depth": 4},
                            },
                            {"id": "plain", "kind": "set", "fields": {"lane": "plain"}},
                        ],
                        "edges": [
                            {"from": "start", "from_port": "main", "to": "gate", "to_port": "main"},
                            {"from": "gate", "from_port": "nested", "to": "call", "to_port": "main"},
                            {"from": "gate", "from_port": "plain", "to": "plain", "to_port": "main"},
                        ],
                    }
                },
            )
            plan = call(
                base,
                "/api/workflows/parent-flow/plan",
                method="POST",
                payload={"revision": parent["revision"]},
            )
            assert plan["dry_run"] is True
            assert any(node["kind"] == "switch" and node.get("switch_branches") for node in plan["nodes"])
            queued = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={
                    "workflow_id": "parent-flow",
                    "revision": parent["revision"],
                    "input": {"task": "nested"},
                },
            )
            view = wait_run(base, queued["run_id"])
            assert view["state"] == "succeeded", view
            assert view["switch_traces"][0]["branch"] == "nested"
            assert view["subworkflow_traces"][0]["workflow_id"] == "child-flow"
            catalog = call(base, "/api/navigator")
            assert any(item["id"] == "brief" for item in catalog["studio_skills"])
            assert any(item["id"] == "files" for item in catalog["mcp_connectors"])
    print(json.dumps({"studio_phase6_api": "passed"}))


if __name__ == "__main__":
    main()
