"""Exercise Studio routine and workspace-memory endpoints."""

import json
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
        return json.loads(raw) if raw else None


def workflow(mode):
    return {
        "schema_version": 9,
        "id": "studio-memory",
        "name": "Studio memory",
        "permission_mode": mode,
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {
                "id": "store",
                "kind": "memory",
                "memory": {
                    "operation": "write",
                    "namespace": "studio",
                    "key": "note",
                    "value": "from-api",
                    "scope": "workspace",
                },
            },
            {
                "id": "writer",
                "kind": "agent",
                "agent_id": "local-writer",
                "agent": {
                    "profile_id": "local-writer",
                    "prompt": "Write from the routine input.",
                    "output_field": "reply",
                },
            },
        ],
        "edges": [
            {"from": "start", "from_port": "main", "to": "store", "to_port": "main"},
            {"from": "store", "from_port": "main", "to": "writer", "to_port": "main"},
        ],
    }


def main():
    binary = test_binary()
    with TemporaryDirectory() as directory:
        with launch(binary, Path(directory) / "workspace.sqlite") as base:
            saved = call(
                base,
                "/api/workflows",
                method="POST",
                status=201,
                payload={"workflow": workflow("full_access"), "expected_revision": None},
            )
            created = call(
                base,
                "/api/workspace-memory",
                method="POST",
                status=201,
                payload={
                    "namespace": "studio",
                    "key": "seed",
                    "value": "hello",
                    "tags": ["notes"],
                    "scope": "workspace",
                },
            )
            assert created["key"] == "seed"
            listed = call(base, "/api/workspace-memory")
            assert any(entry["id"] == created["id"] for entry in listed)
            searched = call(
                base,
                "/api/workspace-memory/search",
                method="POST",
                payload={"query": "hello", "namespace": "studio"},
            )
            assert searched[0]["key"] == "seed"
            call(
                base,
                "/api/workspace-memory",
                method="POST",
                status=400,
                payload={
                    "namespace": "studio",
                    "key": "secret",
                    "value": "sk-live-secret",
                    "scope": "workspace",
                },
            )

            routine = call(
                base,
                "/api/routines",
                method="POST",
                status=201,
                payload={
                    "id": "studio-routine",
                    "name": "Studio routine",
                    "workflow_id": "studio-memory",
                    "trigger": {"trigger_type": "manual"},
                    "permission_mode": "full_access",
                    "enabled": True,
                    "input": {"text": "hello"},
                },
            )
            encoded = json.dumps(routine)
            assert "api_key" not in encoded
            assert "sk-" not in encoded
            planned = call(base, "/api/routines/studio-routine/plan", method="POST", payload={})
            assert planned["history"]["dry_run"] is True
            ran = call(
                base,
                "/api/routines/studio-routine/run",
                method="POST",
                payload={"input": {}},
            )
            assert ran["run_id"]
            history = []
            for _ in range(40):
                history = call(base, "/api/routines/studio-routine/runs")
                if history and history[0]["status"] in {"succeeded", "failed", "dead_letter"}:
                    break
            else:
                raise AssertionError(history)
            memory = call(base, "/api/workspace-memory/workspace:studio:note")
            assert memory["value"] == "from-api"
            catalog = call(base, "/api/navigator")
            assert any(item["id"] == "studio-routine" for item in catalog["routines"])
            assert any(item["key"] == "note" for item in catalog["memory"])
            call(base, f"/api/workspace-memory/{created['id']}", method="DELETE", status=204)
            call(base, "/api/routines/studio-routine/disable", method="POST", payload={})
            disabled = call(base, "/api/routines/studio-routine")
            assert disabled["enabled"] is False
            call(base, "/api/routines/studio-routine", method="DELETE", status=204)
            assert saved["revision"] == 1
    print(json.dumps({"workspace_api": "passed"}))


if __name__ == "__main__":
    main()
