"""Exercise Studio agent profile, plan, and delegation trace endpoints."""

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
        return json.loads(raw) if raw else None


def workflow(mode):
    return {
        "schema_version": 8,
        "id": "studio-agents",
        "name": "Studio agents",
        "permission_mode": mode,
        "nodes": [
            {"id": "start", "kind": "manual"},
            {
                "id": "writer",
                "kind": "agent",
                "agent_id": "local-writer",
                "agent": {
                    "profile_id": "local-writer",
                    "prompt": "Write from the input.",
                    "output_field": "reply",
                },
            },
            {
                "id": "reviewer",
                "kind": "agent",
                "agent_id": "local-reviewer",
                "agent": {
                    "profile_id": "local-reviewer",
                    "fallback_provider_id": "llama-local",
                    "prompt": "Review the writer.",
                    "output_field": "review",
                },
            },
        ],
        "edges": [
            {"from": "start", "from_port": "main", "to": "writer", "to_port": "main"},
            {"from": "writer", "from_port": "main", "to": "reviewer", "to_port": "main"},
        ],
    }


def main():
    binary = test_binary()
    with TemporaryDirectory() as directory:
        with launch(binary, Path(directory) / "agents.sqlite") as base:
            listed = call(base, "/api/agent-profiles")
            assert any(profile["id"] == "local-writer" for profile in listed)
            created = call(
                base,
                "/api/agent-profiles",
                method="POST",
                status=201,
                payload={
                    "id": "cloud-critic",
                    "name": "Cloud critic",
                    "harness": "openai_compatible",
                    "provider_id": "llama-local",
                    "fallback_provider_id": "llama-local",
                    "routing_classification": "standard",
                    "routing_locality": "local",
                    "permission_mode": "auto",
                    "max_delegation_depth": 3,
                    "timeout_ms": 15000,
                    "system_instructions": "Critique the previous step.",
                },
            )
            assert created["id"] == "cloud-critic"
            encoded = json.dumps(created)
            assert "api_key" not in encoded
            assert "sk-" not in encoded

            catalog = call(base, "/api/navigator")
            assert any(agent["id"] == "cloud-critic" for agent in catalog["agents"])

            saved = call(
                base,
                "/api/workflows",
                method="POST",
                status=201,
                payload={"workflow": workflow("plan"), "expected_revision": None},
            )
            plan = call(base, "/api/workflows/studio-agents/plan", method="POST", payload={})
            writer = next(node for node in plan["nodes"] if node["id"] == "writer")
            assert plan["dry_run"] is True
            assert writer["agent_id"] == "local-writer"
            assert writer["provider_id"] == "llama-local"
            assert writer["harness"] == "local_llama"
            node_plan = call(
                base,
                "/api/workflows/studio-agents/agent-nodes/reviewer/plan",
                method="POST",
                payload={"revision": saved["revision"]},
            )
            assert node_plan["agent_id"] == "local-reviewer"
            assert node_plan["fallback_provider_id"] == "llama-local"
            assert node_plan["dry_run"] is True

            call(
                base,
                "/api/workflows",
                method="POST",
                status=201,
                payload={"workflow": workflow("manual"), "expected_revision": saved["revision"]},
            )
            queued = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={"workflow_id": "studio-agents", "input": {"text": "hello"}},
            )
            # The worker writes the trace when it reaches the node: asked for until then,
            # for a time and not for a number of requests a fast machine can use up first.
            traces = []
            deadline = time.monotonic() + 30
            while not any(trace["node_id"] == "writer" for trace in traces):
                if time.monotonic() > deadline:
                    raise AssertionError(traces)
                time.sleep(0.05)
                traces = call(base, f"/api/runs/{queued['run_id']}/delegation-traces")
            writer_trace = next(trace for trace in traces if trace["node_id"] == "writer")
            assert writer_trace["agent_id"] == "local-writer"
            assert writer_trace["provider_id"] == "llama-local"
            encoded_traces = json.dumps(traces)
            assert "api_key" not in encoded_traces
            call(
                base,
                "/api/agent-profiles/cloud-critic",
                method="DELETE",
                status=204,
            )
    print(json.dumps({"studio_agent_api": "passed"}))


if __name__ == "__main__":
    main()
