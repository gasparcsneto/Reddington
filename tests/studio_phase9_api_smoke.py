"""Exercise schema-13 compare nodes, plan preview, live arena runs, and winner picks."""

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
    for _ in range(160):
        view = call(base, f"/api/runs/{run_id}")
        if view["state"] in {"succeeded", "dead_letter", "cancelled"}:
            return view
        time.sleep(0.05)
    raise AssertionError(f"run {run_id} did not finish")


def arena_workflow(workflow_id, node_mode=None):
    node = {
        "id": "arena",
        "kind": "compare",
        "compare": {
            "prompt": "Answer briefly.",
            "strategy": "manual_pick",
            "candidates": [
                {
                    "id": "standard",
                    "agent_id": "local-writer",
                    "routing_classification": "standard",
                },
                {
                    "id": "abliterated",
                    "agent_id": "local-reviewer",
                    "routing_classification": "abliterated",
                },
            ],
        },
    }
    if node_mode:
        node["permission_mode"] = node_mode
    return {
        "schema_version": 13,
        "id": workflow_id,
        "name": "Arena smoke",
        "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "manual"},
            node,
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "arena", "to_port": "main"}],
    }


def main():
    binary = test_binary()
    with TemporaryDirectory() as directory:
        with launch(binary, Path(directory) / "phase9.sqlite") as base:
            templates = call(base, "/api/workflow-templates")
            ids = {item["id"] for item in templates}
            assert "model-arena-standard-vs-abliterated" in ids
            created = call(
                base,
                "/api/workflow-templates/model-arena-standard-vs-abliterated/instantiate",
                method="POST",
                status=201,
                payload={},
            )
            assert created["workflow"]["workflow"]["schema_version"] == 13

            legacy = call(
                base,
                "/api/workflows",
                method="POST",
                status=201,
                payload={
                    "workflow": {
                        "schema_version": 12,
                        "id": "legacy-twelve",
                        "name": "Legacy twelve",
                        "nodes": [
                            {"id": "start", "kind": "manual"},
                            {
                                "id": "mark",
                                "kind": "set",
                                "fields": {"ok": True},
                                "retry": {"max_retries": 1, "backoff_ms": 10},
                            },
                        ],
                        "edges": [
                            {
                                "from": "start",
                                "from_port": "main",
                                "to": "mark",
                                "to_port": "main",
                            }
                        ],
                    },
                    "expected_revision": None,
                },
            )
            assert legacy["workflow"]["schema_version"] == 12

            saved = call(
                base,
                "/api/workflows",
                method="POST",
                status=201,
                payload={"workflow": arena_workflow("arena-live"), "expected_revision": None},
            )
            assert saved["workflow"]["schema_version"] == 13
            queued = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={"workflow_id": "arena-live", "input": {"prompt": "hello arena"}},
            )
            finished = wait_run(base, queued["run_id"])
            assert finished["state"] == "succeeded", finished
            comparisons = call(base, f"/api/runs/{queued['run_id']}/comparisons")
            assert len(comparisons) == 1
            assert len(comparisons[0]["candidates"]) == 2
            classes = {item["model_class"] for item in comparisons[0]["candidates"]}
            assert classes == {"standard", "abliterated"}
            encoded = json.dumps(comparisons)
            assert "sk-" not in encoded
            picked = call(
                base,
                f"/api/runs/{queued['run_id']}/comparisons/arena/winner",
                method="POST",
                payload={"candidate_id": "abliterated"},
            )
            assert picked["winner_candidate_id"] == "abliterated"

            call(
                base,
                "/api/workflows",
                method="POST",
                status=201,
                payload={
                    "workflow": arena_workflow("arena-plan", node_mode="plan"),
                    "expected_revision": None,
                },
            )
            plan = call(
                base,
                "/api/workflows/arena-plan/plan",
                method="POST",
                payload={},
            )
            arena_plan = next(node for node in plan["nodes"] if node["id"] == "arena")
            assert len(arena_plan["compare_candidates"]) == 2
            planned = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={"workflow_id": "arena-plan", "input": {"prompt": "plan me"}},
            )
            planned_view = wait_run(base, planned["run_id"])
            assert planned_view["state"] == "succeeded", planned_view
            planned_comparisons = call(base, f"/api/runs/{planned['run_id']}/comparisons")
            assert all(item["status"] == "planned" for item in planned_comparisons[0]["candidates"])
            planned_encoded = json.dumps(planned_view)
            assert "sk-" not in planned_encoded
            assert "api_key=" not in planned_encoded


if __name__ == "__main__":
    main()
