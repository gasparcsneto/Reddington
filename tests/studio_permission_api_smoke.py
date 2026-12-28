"""Exercise Studio permission-mode, plan, and navigator endpoints."""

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


def wait_for_approval(base, run_id, timeout_s=10):
    """Wait for the real worker gate; fast HTTP polling is not a time budget."""
    deadline = time.monotonic() + timeout_s
    run = None
    while time.monotonic() < deadline:
        run = call(base, f"/api/runs/{run_id}")
        if run["state"] in {"succeeded", "dead_letter", "cancelled", "failed"}:
            raise AssertionError(run)
        states = {step["node_id"]: step["state"] for step in run["steps"]}
        if states.get("ask") == "awaiting_approval":
            return run
        time.sleep(0.025)
    raise AssertionError(run)


def workflow(mode):
    return {
        "schema_version": 7,
        "id": "studio-modes",
        "name": "Studio modes",
        "permission_mode": mode,
        "nodes": [
            {"id": "start", "kind": "manual"},
            {
                "id": "ask",
                "kind": "llm",
                "model": {
                    "provider_id": "llama-local",
                    "prompt": "Reply briefly.",
                    "output_field": "reply",
                },
            },
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "ask", "to_port": "main"}],
    }


def main():
    binary = test_binary()
    with TemporaryDirectory() as directory:
        with launch(binary, Path(directory) / "permission.sqlite") as base:
            catalog = call(base, "/api/navigator")
            assert catalog["providers"][0]["id"] == "llama-local"
            assert any(agent["id"] == "local" for agent in catalog["agents"])
            encoded = json.dumps(catalog)
            assert "api_key\"" not in encoded
            assert "sk-" not in encoded

            saved = call(
                base,
                "/api/workflows",
                method="POST",
                status=201,
                payload={"workflow": workflow("auto"), "expected_revision": None},
            )
            mode = call(base, "/api/workflows/studio-modes/permission-mode")
            assert mode["permission_mode"] == "auto"
            updated = call(
                base,
                "/api/workflows/studio-modes/permission-mode",
                method="PUT",
                payload={"permission_mode": "plan", "expected_revision": saved["revision"]},
            )
            assert updated["permission_mode"] == "plan"
            plan = call(base, "/api/workflows/studio-modes/plan", method="POST", payload={})
            assert plan["dry_run"] is True
            assert plan["nodes"][1]["provider_id"] == "llama-local"
            call(
                base,
                "/api/runs",
                method="POST",
                status=400,
                payload={"workflow_id": "studio-modes", "input": {}},
            )
            call(
                base,
                "/api/workflows/studio-modes/permission-mode",
                method="PUT",
                payload={
                    "permission_mode": "manual",
                    "expected_revision": updated["revision"],
                },
            )
            queued = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={"workflow_id": "studio-modes", "input": {"text": "hello"}},
            )
            wait_for_approval(base, queued["run_id"])
            gates = call(base, f"/api/runs/{queued['run_id']}/permission-gates")
            assert gates[0]["node_id"] == "ask"
            approved = call(
                base,
                f"/api/runs/{queued['run_id']}/steps/ask/permission-approval",
                method="POST",
                payload={},
            )
            assert approved["state"] == "approved"
    print(json.dumps({"studio_permission_api": "passed"}))


if __name__ == "__main__":
    main()
