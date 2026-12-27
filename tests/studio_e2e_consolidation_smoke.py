"""Exercise the consolidated Studio stack across workspaces, providers, runs, and chat."""

import http.client
import json
import os
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.parse import urlparse
from urllib.request import Request, urlopen

from server_harness import launch, test_binary
from stand_in_model import serving

WORKSPACE = "studio-e2e"


def scoped(path, workspace_id=WORKSPACE):
    join = "&" if "?" in path else "?"
    return f"{path}{join}workspace_id={workspace_id}"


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


SECRET_VALUES = (
    "e2e-standard-configured",
    "e2e-abliterated-configured",
    "e2e-mcp-configured",
)


def assert_secret_hygiene(payload):
    encoded = json.dumps(payload)
    assert "sk-" not in encoded, encoded
    assert "api_key=" not in encoded.lower(), encoded
    assert "Bearer " not in encoded, encoded
    assert '"api_key"' not in encoded, encoded
    for secret in SECRET_VALUES:
        assert secret not in encoded, encoded


def read_sse(base, path, limit=16, timeout=6):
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


def wait_gate(base, run_id):
    for _ in range(160):
        view = call(base, f"/api/runs/{run_id}")
        pending = [step["node_id"] for step in view["steps"] if step["state"] == "awaiting_approval"]
        if pending:
            return view, pending[0]
        if view["state"] in {"succeeded", "dead_letter", "cancelled"}:
            return view, None
        time.sleep(0.05)
    raise AssertionError(f"run {run_id} did not reach an approval gate or finish")


def wait_run(base, run_id):
    for _ in range(200):
        view = call(base, f"/api/runs/{run_id}")
        if view["state"] in {"succeeded", "dead_letter", "cancelled"}:
            return view
        time.sleep(0.05)
    raise AssertionError(f"run {run_id} did not finish")


def snapshot_side_effects(base):
    memory = call(base, scoped("/api/workspace-memory"))
    checkpoints = call(base, scoped("/api/checkpoints"))
    return {
        "memory": [(item["id"], item.get("value"), item.get("updated_at")) for item in memory],
        "checkpoints": [item["id"] for item in checkpoints],
    }


def consolidation_workflow():
    retry = {"max_retries": 1, "backoff_ms": 10}
    return {
        "schema_version": 13,
        "id": "studio-stack",
        "name": "Consolidation stack",
        "permission_mode": "manual",
        "nodes": [
            {
                "id": "start",
                "kind": "trigger",
                "trigger": {"trigger_type": "manual"},
            },
            {
                "id": "store",
                "kind": "memory",
                "memory": {
                    "operation": "write",
                    "namespace": "studio",
                    "key": "stack-note",
                    "value": "remembered",
                    "scope": "workspace",
                },
                "retry": retry,
                "on_error": "fail",
            },
            {
                "id": "gate",
                "kind": "switch",
                "switch": {
                    "rules": [
                        {
                            "branch": "arena",
                            "path": ["task"],
                            "op": "equals",
                            "value": "arena",
                        }
                    ],
                    "default_branch": "plain",
                },
                "retry": retry,
                "on_error": "fail",
            },
            {
                "id": "arena",
                "kind": "compare",
                "compare": {
                    "prompt": "Answer briefly.",
                    "strategy": "manual_pick",
                    "candidates": [
                        {
                            "id": "standard",
                            "provider_id": "studio-standard",
                            "agent_id": "studio-hybrid",
                            "routing_classification": "standard",
                        },
                        {
                            "id": "abliterated",
                            "provider_id": "studio-abliterated",
                            "routing_classification": "abliterated",
                        },
                    ],
                },
                "retry": retry,
                "on_error": "fail",
            },
            {"id": "plain", "kind": "set", "fields": {"lane": "plain"}},
            {
                "id": "save",
                "kind": "checkpoint",
                "checkpoint": {"label": "stack-pause", "action": "save"},
                "retry": retry,
                "on_error": "fail",
            },
        ],
        "edges": [
            {"from": "start", "from_port": "main", "to": "store", "to_port": "main"},
            {"from": "store", "from_port": "main", "to": "gate", "to_port": "main"},
            {"from": "gate", "from_port": "arena", "to": "arena", "to_port": "main"},
            {"from": "gate", "from_port": "plain", "to": "plain", "to_port": "main"},
            {"from": "arena", "from_port": "main", "to": "save", "to_port": "main"},
        ],
    }


def main():
    binary = test_binary()
    os.environ["STUDIO_STANDARD_API_KEY"] = SECRET_VALUES[0]
    os.environ["STUDIO_ABLITERATED_API_KEY"] = SECRET_VALUES[1]
    os.environ["MCP_API_KEY"] = SECRET_VALUES[2]
    with TemporaryDirectory() as directory:
        # The local provider answers from a stand-in: a candidate whose model fails has no reply.
        with serving() as model, launch(binary, Path(directory) / "consolidation.sqlite") as base:
            created = call(
                base,
                "/api/workspaces",
                method="POST",
                status=201,
                payload={
                    "id": WORKSPACE,
                    "name": "Studio E2E",
                    "description": "Phase 10 consolidation workspace",
                    "default_permission_mode": "manual",
                },
            )
            assert created["id"] == WORKSPACE
            listed = call(base, "/api/workspaces")
            assert any(item["id"] == WORKSPACE for item in listed)
            switched = call(base, f"/api/workspaces/{WORKSPACE}")
            assert switched["default_permission_mode"] == "manual"

            standard = call(
                base,
                "/api/model-providers",
                method="POST",
                status=201,
                payload={
                    "id": "studio-standard",
                    "name": "Studio Standard",
                    "kind": "openai_compatible",
                    "classification": "standard",
                    "locality": "cloud",
                    "model_id": "openai/gpt-4o-mini",
                    # A cloud endpoint that refuses the connection at once: the run gets
                    # through on the local provider, and nothing leaves this machine.
                    "base_url": "https://127.0.0.1:9/v1",
                    "api_key_env": "STUDIO_STANDARD_API_KEY",
                    "enabled": True,
                },
            )
            abliterated = call(
                base,
                "/api/model-providers",
                method="POST",
                status=201,
                payload={
                    "id": "studio-abliterated",
                    "name": "Studio Abliterated",
                    "kind": "openai_compatible",
                    "classification": "abliterated",
                    "locality": "local",
                    "model_id": "llama3.2",
                    "base_url": model,
                    "api_key_env": "STUDIO_ABLITERATED_API_KEY",
                    "enabled": True,
                },
            )
            assert standard["api_key_env"] == "STUDIO_STANDARD_API_KEY"
            assert abliterated["classification"] == "abliterated"
            assert_secret_hygiene(standard)
            assert_secret_hygiene(abliterated)
            call(
                base,
                "/api/model-providers",
                method="POST",
                status=422,
                payload={
                    "id": "leaky-provider",
                    "name": "Leaky",
                    "kind": "openai_compatible",
                    "classification": "standard",
                    "locality": "cloud",
                    "model_id": "openai/gpt-4o-mini",
                    "base_url": "https://openrouter.ai/api/v1",
                    "api_key_env": "STUDIO_STANDARD_API_KEY",
                    "api_key": "sk-secret",
                },
            )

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
            checked = call(base, "/api/mcp-connectors/files/check", method="POST")
            assert "issues" in checked
            agent = call(
                base,
                "/api/agent-profiles",
                method="POST",
                status=201,
                payload={
                    "id": "studio-hybrid",
                    "name": "Studio hybrid",
                    "harness": "openai_compatible",
                    "provider_id": "studio-standard",
                    "fallback_provider_id": "studio-abliterated",
                    "routing_classification": "standard",
                    "routing_locality": "cloud",
                    "skill_ids": ["brief"],
                    "allowed_skills": ["brief"],
                    "allowed_tools": ["files"],
                    "permission_mode": "manual",
                    "max_delegation_depth": 3,
                    "timeout_ms": 15000,
                    "system_instructions": "Use the bound skill and MCP connector.",
                    "enabled": True,
                },
            )
            assert skill["id"] == "brief"
            assert connector["api_key_env"] == "MCP_API_KEY"
            assert agent["skill_ids"] == ["brief"]
            assert agent["allowed_tools"] == ["files"]
            assert agent["fallback_provider_id"] == "studio-abliterated"
            assert_secret_hygiene(skill)
            assert_secret_hygiene(connector)
            assert_secret_hygiene(checked)
            assert_secret_hygiene(agent)

            saved = call(
                base,
                scoped("/api/workflows"),
                method="POST",
                status=201,
                payload={"workflow": consolidation_workflow(), "expected_revision": None},
            )
            assert saved["workflow"]["schema_version"] == 13
            assert saved["workflow"]["permission_mode"] == "manual"
            default_list = call(base, "/api/workflows")
            scoped_list = call(base, scoped("/api/workflows"))
            assert all(item["id"] != "studio-stack" for item in default_list)
            assert any(item["id"] == "studio-stack" for item in scoped_list)

            before_plan = snapshot_side_effects(base)
            plan = call(
                base,
                "/api/workflows/studio-stack/plan",
                method="POST",
                payload={"revision": saved["revision"]},
            )
            assert plan["dry_run"] is True
            assert_secret_hygiene(plan)
            after_plan = snapshot_side_effects(base)
            assert after_plan == before_plan, (before_plan, after_plan)

            queued = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={
                    "workflow_id": "studio-stack",
                    "revision": saved["revision"],
                    "input": {"task": "arena", "prompt": "hello studio"},
                },
            )
            run_id = queued["run_id"]
            view, gate = wait_gate(base, run_id)
            assert gate, view
            events = read_sse(base, f"/api/runs/{run_id}/events")
            assert_secret_hygiene(events)
            assert any(event.get("type") == "approval_required" for event in events), events
            pending = call(base, scoped("/api/approvals", WORKSPACE) + "&state=pending")
            assert any(item["run_id"] == run_id and item["state"] == "awaiting_approval" for item in pending), pending

            approved_nodes = []
            while True:
                view, gate = wait_gate(base, run_id)
                if gate is None:
                    break
                inbox = call(base, scoped("/api/approvals") + "&state=pending")
                assert any(
                    item["run_id"] == run_id and item["node_id"] == gate and item["state"] == "awaiting_approval"
                    for item in inbox
                ), inbox
                approved = call(
                    base,
                    f"/api/approvals/{run_id}/{gate}/approve",
                    method="POST",
                    payload={"note": "resume"},
                )
                assert approved["state"] == "approved"
                approved_nodes.append(gate)
            finished = wait_run(base, run_id)
            assert finished["state"] == "succeeded", finished
            assert "store" in approved_nodes
            assert "arena" in approved_nodes
            assert "save" in approved_nodes
            telemetry = call(base, f"/api/runs/{run_id}/telemetry")
            assert telemetry["nodes"]
            assert_secret_hygiene(telemetry)
            comparisons = call(base, f"/api/runs/{run_id}/comparisons")
            assert len(comparisons) == 1
            assert len(comparisons[0]["candidates"]) == 2
            classes = {item["model_class"] for item in comparisons[0]["candidates"]}
            assert classes == {"standard", "abliterated"}
            assert_secret_hygiene(comparisons)
            memory = call(base, scoped("/api/workspace-memory"))
            assert any(item["key"] == "stack-note" for item in memory)

            picked = call(
                base,
                f"/api/runs/{run_id}/comparisons/arena/winner",
                method="POST",
                payload={"candidate_id": "abliterated"},
            )
            assert picked["winner_candidate_id"] == "abliterated"

            checkpoints = call(base, scoped("/api/checkpoints"))
            saved_checkpoint = next(item for item in checkpoints if item["label"] == "stack-pause")
            teleported = call(
                base,
                f"/api/checkpoints/{saved_checkpoint['id']}/teleport",
                method="POST",
                payload={
                    "provider_id": "studio-abliterated",
                    "classification": "abliterated",
                    "locality": "local",
                    "label": "stack-pause → abliterated",
                },
            )
            assert teleported["checkpoint"]["provider_id"] == "studio-abliterated"
            bundle = call(base, f"/api/checkpoints/{teleported['checkpoint']['id']}/export")
            assert bundle["kind"] == "reddington.teleport"
            assert_secret_hygiene(bundle)
            imported_checkpoint = call(
                base,
                scoped("/api/checkpoints/import"),
                method="POST",
                status=201,
                payload=bundle,
            )
            assert imported_checkpoint["label"] == "stack-pause → abliterated"

            thread = call(
                base,
                scoped("/api/side-chat/threads"),
                method="POST",
                status=201,
                payload={
                    "title": "Explore later",
                    "workflow_id": "studio-stack",
                    "session_id": "studio",
                },
            )
            turn = call(
                base,
                f"/api/side-chat/threads/{thread['id']}/messages",
                method="POST",
                status=201,
                payload={"content": "What if we used a local model?", "role": "user",
                         "provider_id": "studio-abliterated"},
            )
            # A model wrote the answer; the side chat used to write a fixed sentence itself.
            assert turn["provider_id"] == "studio-abliterated" and "Stand-in model reply" in turn["assistant"]["content"], turn
            after_chat = call(base, f"/api/runs/{run_id}")
            assert after_chat["output"] == finished["output"]
            promoted = call(
                base,
                f"/api/side-chat/threads/{thread['id']}/promote",
                method="POST",
                payload={
                    "target": "memory",
                    "namespace": "studio",
                    "key": "side-note",
                    "message_id": turn["assistant"]["id"],
                },
            )
            assert promoted["memory_id"]
            memory = call(base, scoped("/api/workspace-memory"))
            assert any(item["key"] == "side-note" for item in memory)
            isolated = call(base, f"/api/runs/{run_id}")
            assert isolated["output"] == finished["output"]

            exported = call(base, f"/api/workflows/studio-stack/export")
            assert exported["format"] == "reddington.workflow"
            assert_secret_hygiene(exported)
            imported = call(
                base,
                scoped("/api/workflows/import"),
                method="POST",
                status=201,
                payload={"bundle": exported, "workflow_id": "studio-stack-copy"},
            )
            assert imported["workflow"]["id"] == "studio-stack-copy"
            recopied = call(base, scoped("/api/workflows"))
            assert any(item["id"] == "studio-stack-copy" for item in recopied)

            catalog = call(base, scoped("/api/navigator"))
            assert any(item["id"] == "studio-standard" for item in catalog["providers"])
            assert any(item["id"] == "studio-hybrid" for item in catalog["agents"])
            assert any(item["id"] == "brief" for item in catalog["studio_skills"])
            assert any(item["id"] == "files" for item in catalog["mcp_connectors"])
            assert_secret_hygiene(catalog)
    print(json.dumps({"studio_e2e_consolidation": "passed"}))


if __name__ == "__main__":
    main()
