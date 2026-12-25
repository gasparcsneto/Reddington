"""Exercise NL workflow generation, generated schema layout, and visual replay timelines."""

import json
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

WORKSPACE = "phase17-lab"
SECRET = "sk-phase17-secret-token"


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
        if not raw or response.headers.get_content_type() != "application/json":
            return raw
        return json.loads(raw)


def assert_secret_hygiene(payload):
    encoded = payload if isinstance(payload, str) else json.dumps(payload)
    assert "sk-" not in encoded, encoded
    assert SECRET not in encoded, encoded
    assert "api_key=" not in encoded.lower(), encoded
    assert "Bearer " not in encoded, encoded


def graph_of(result):
    workflow = result.get("workflow") or result
    assert workflow["schema_version"] >= 18, workflow
    assert workflow["nodes"], workflow
    assert workflow["edges"], workflow
    return workflow


def assert_layout(workflow):
    positions = []
    for node in workflow["nodes"]:
        position = node.get("position")
        assert position and "x" in position and "y" in position, node
        positions.append((position["x"], position["y"]))
    assert len(positions) == len(set(positions)), positions


def kinds(workflow):
    return {node["kind"] for node in workflow["nodes"]}


def bind_ids(workflow):
    bound = set()
    for node in workflow["nodes"]:
        if node.get("model", {}).get("provider_id"):
            bound.add(node["model"]["provider_id"])
        for candidate in (node.get("compare") or {}).get("candidates") or []:
            if candidate.get("provider_id"):
                bound.add(candidate["provider_id"])
        if node.get("agent", {}).get("provider_id"):
            bound.add(node["agent"]["provider_id"])
    return bound


def pin_non_roots(workflow):
    pinned = json.loads(json.dumps(workflow))
    for node in pinned["nodes"]:
        if node["kind"] in {"manual", "trigger"}:
            continue
        node["pin_enabled"] = True
        node["pinned_output"] = {"ok": True, "node": node["id"], "prompt": "pinned"}
    pinned["permission_mode"] = "full_access"
    return pinned


def wait_run(base, run_id, timeout=8):
    deadline = time.time() + timeout
    run = None
    while time.time() < deadline:
        run = call(base, f"/api/runs/{run_id}")
        if run["state"] in {"succeeded", "dead_letter", "cancelled"}:
            return run
        time.sleep(0.05)
    raise AssertionError(run)


def main():
    binary = test_binary()
    with TemporaryDirectory() as directory:
        with launch(binary, Path(directory) / "phase17.sqlite") as base:
            call(
                base,
                "/api/workspaces",
                method="POST",
                status=201,
                payload={"id": WORKSPACE, "name": "Phase 17 lab"},
            )
            call(
                base,
                "/api/model-providers",
                method="POST",
                status=201,
                payload={
                    "id": "phase17-standard",
                    "name": "Phase 17 Standard",
                    "kind": "openai_compatible",
                    "classification": "standard",
                    "locality": "local",
                    "model_id": "studio-standard",
                    "base_url": "http://127.0.0.1:9/v1",
                    "enabled": True,
                },
            )
            call(
                base,
                "/api/model-providers",
                method="POST",
                status=201,
                payload={
                    "id": "phase17-abliterated",
                    "name": "Phase 17 Abliterated",
                    "kind": "openai_compatible",
                    "classification": "abliterated",
                    "locality": "local",
                    "model_id": "studio-abliterated",
                    "base_url": "http://127.0.0.1:9/v1",
                    "enabled": True,
                },
            )

            portuguese = call(
                base,
                "/api/workflows/generate",
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "prompt": "Pesquisar documentos RAG, comparar standard vs abliterated e salvar na memória",
                    "mode": "replace",
                },
            )
            assert portuguese["source"] == "planner", portuguese
            assert portuguese["summary"], portuguese
            rag = graph_of(portuguese)
            assert {"trigger", "knowledge", "compare", "memory"} <= kinds(rag), rag
            assert_layout(rag)
            bound = bind_ids(rag)
            assert "phase17-standard" in bound, bound
            assert "phase17-abliterated" in bound, bound
            assert_secret_hygiene(portuguese)

            english = call(
                base,
                "/api/workflows/generate",
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "prompt": "Fetch an HTTP API, transform the JSON, then switch and route the result",
                    "provider_id": "llama-local",
                    "mode": "replace",
                },
            )
            assert english["source"] in {"planner", "provider"}, english
            http = graph_of(english)
            assert {"trigger", "http", "transform", "switch"} <= kinds(http), http
            assert_layout(http)
            assert_secret_hygiene(english)

            runnable = pin_non_roots(rag)
            runnable["id"] = "phase17-generated"
            runnable["name"] = "Phase 17 generated"
            call(
                base,
                scoped("/api/workflows"),
                method="POST",
                status=201,
                payload={"workflow": runnable, "expected_revision": None},
            )
            queued = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={
                    "workflow_id": "phase17-generated",
                    "input": {"prompt": "replay me", "note": SECRET},
                },
            )
            finished = wait_run(base, queued["run_id"])
            assert finished["state"] == "succeeded", finished
            timeline = call(base, f"/api/runs/{queued['run_id']}/timeline")
            assert timeline["run_id"] == queued["run_id"], timeline
            steps = timeline["steps"]
            assert len(steps) == len(runnable["nodes"]), timeline
            indexes = [step["step_index"] for step in steps]
            assert indexes == list(range(len(steps))), indexes
            started = [step.get("started_at") or 0 for step in steps]
            assert started == sorted(started), started
            for step in steps:
                assert step["node_id"], step
                assert step["node_kind"], step
                assert step["status"] in {"ok", "skipped", "planned", "retried"}, step
                assert "duration_ms" in step, step
                assert "pinned" in step, step
                assert "retries" in step, step
                assert "input_preview" in step, step
                assert "output_preview" in step, step
                if step["node_kind"] not in {"trigger", "manual"}:
                    assert step["pinned"] is True, step
                    assert step["duration_ms"] == 0, step
            assert_secret_hygiene(timeline)
            encoded = json.dumps(timeline)
            assert "[redacted]" in encoded or SECRET not in encoded, timeline


if __name__ == "__main__":
    main()
