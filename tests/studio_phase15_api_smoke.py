"""Exercise workspace knowledge ingest, ranked search, and schema-15 knowledge nodes."""

import json
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

WORKSPACE = "phase15-lab"
OTHER = "phase15-other"
SECRET = "sk-phase15-secret-token"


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
    assert SECRET not in encoded, encoded
    assert "api_key=" not in encoded.lower(), encoded
    assert "Bearer " not in encoded, encoded


def wait_run(base, run_id, wanted, timeout=8):
    deadline = time.time() + timeout
    run = None
    while time.time() < deadline:
        run = call(base, f"/api/runs/{run_id}")
        if run["state"] in wanted:
            return run
        time.sleep(0.05)
    raise AssertionError(run)


LONG_DOC = (
    "Reddington Studio keeps a local workspace knowledge base for retrieval augmented answers.\n\n"
    + ("Canvas nodes stay visually navigable while Chat and Split reuse the same citations. " * 18)
    + "\n\nOperators search chunks with BM25 ranking and feed context_text into compare arenas."
)


def search_workflow(workflow_id, *, mode="full_access", pin_transform=False):
    nodes = [
        {"id": "start", "kind": "manual"},
        {
            "id": "retrieve",
            "kind": "knowledge",
            "knowledge": {
                "operation": "search",
                "query": "{{input.prompt}}",
                "top_k": 3,
                "tag": "rag",
            },
        },
        {
            "id": "shape",
            "kind": "transform",
            "transform": {"operation": "pick", "keys": ["query", "count", "context_text"]},
        },
    ]
    if pin_transform:
        nodes[2]["pin_enabled"] = True
        nodes[2]["pinned_output"] = {
            "query": "pinned",
            "count": 1,
            "context_text": "pinned knowledge context",
        }
    return {
        "schema_version": 15,
        "id": workflow_id,
        "name": workflow_id,
        "permission_mode": mode,
        "nodes": nodes,
        "edges": [
            {"from": "start", "from_port": "main", "to": "retrieve", "to_port": "main"},
            {"from": "retrieve", "from_port": "main", "to": "shape", "to_port": "main"},
        ],
    }


def ingest_workflow(workflow_id, *, mode="full_access", node_mode=None):
    node = {
        "id": "store",
        "kind": "knowledge",
        "knowledge": {
            "operation": "ingest",
            "title": "Workflow note {{input.topic}}",
            "content_template": "{{input.summary}}",
            "tags": ["workflow"],
        },
    }
    if node_mode:
        node["permission_mode"] = node_mode
    return {
        "schema_version": 15,
        "id": workflow_id,
        "name": workflow_id,
        "permission_mode": mode,
        "nodes": [
            {"id": "start", "kind": "manual"},
            node,
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "store", "to_port": "main"}],
    }


def main():
    binary = test_binary()
    with TemporaryDirectory() as directory:
        with launch(binary, Path(directory) / "phase15.sqlite") as base:
            call(
                base,
                "/api/workspaces",
                method="POST",
                status=201,
                payload={"id": WORKSPACE, "name": "Phase 15 lab"},
            )
            call(
                base,
                "/api/workspaces",
                method="POST",
                status=201,
                payload={"id": OTHER, "name": "Phase 15 other"},
            )
            created = call(
                base,
                scoped("/api/knowledge/documents"),
                method="POST",
                status=201,
                payload={
                    "id": "studio-rag-notes",
                    "title": "Studio RAG notes",
                    "content": LONG_DOC + f"\n\nDo not keep {SECRET} in the index.",
                    "tags": ["rag", "studio"],
                    "source_type": "markdown",
                },
            )
            assert created["chunk_count"] >= 2, created
            assert_secret_hygiene(created)
            listed = call(base, scoped("/api/knowledge/documents"))
            assert any(item["id"] == "studio-rag-notes" for item in listed)
            isolated = call(base, scoped("/api/knowledge/documents", OTHER))
            assert isolated == []
            ranked = call(
                base,
                scoped("/api/knowledge/search"),
                method="POST",
                payload={"query": "retrieval augmented citations", "top_k": 2, "tag": "rag"},
            )
            assert ranked["count"] >= 1, ranked
            assert ranked["chunks"][0]["document_id"] == "studio-rag-notes"
            assert ranked["chunks"][0]["score"] > 0
            assert "context_text" in ranked and ranked["context_text"]
            assert_secret_hygiene(ranked)
            missed = call(
                base,
                scoped("/api/knowledge/search"),
                method="POST",
                payload={"query": "retrieval augmented citations", "tag": "unrelated"},
            )
            assert missed["count"] == 0

            call(
                base,
                scoped("/api/workflows"),
                method="POST",
                status=201,
                payload={"workflow": search_workflow("phase15-search"), "expected_revision": None},
            )
            live = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={
                    "workflow_id": "phase15-search",
                    "input": {"prompt": "workspace knowledge citations"},
                },
            )
            live_run = wait_run(base, live["run_id"], {"succeeded"})
            retrieve = next(step for step in live_run["steps"] if step["node_id"] == "retrieve")
            assert retrieve["output"]["count"] >= 1
            assert retrieve["output"]["context_text"]
            shape = next(step for step in live_run["steps"] if step["node_id"] == "shape")
            assert "context_text" in shape["output"]
            telemetry = call(base, f"/api/runs/{live['run_id']}/telemetry")
            assert_secret_hygiene(telemetry)

            call(
                base,
                scoped("/api/workflows"),
                method="POST",
                status=201,
                payload={
                    "workflow": search_workflow("phase15-pinned", pin_transform=True),
                    "expected_revision": None,
                },
            )
            pinned = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={
                    "workflow_id": "phase15-pinned",
                    "input": {"prompt": "workspace knowledge citations"},
                },
            )
            pinned_run = wait_run(base, pinned["run_id"], {"succeeded"})
            pinned_shape = next(step for step in pinned_run["steps"] if step["node_id"] == "shape")
            assert pinned_shape["output"]["pinned"] is True
            assert pinned_shape["output"]["context_text"] == "pinned knowledge context"

            before = call(base, scoped("/api/knowledge/documents"))
            call(
                base,
                scoped("/api/workflows"),
                method="POST",
                status=201,
                payload={
                    "workflow": ingest_workflow("phase15-plan", node_mode="plan"),
                    "expected_revision": None,
                },
            )
            planned = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={
                    "workflow_id": "phase15-plan",
                    "input": {"topic": "plan", "summary": "Plan mode must not write knowledge."},
                },
            )
            plan_run = wait_run(base, planned["run_id"], {"succeeded"})
            store = next(step for step in plan_run["steps"] if step["node_id"] == "store")
            assert store["output"]["planned"] is True
            assert store["output"]["written"] is False
            after_plan = call(base, scoped("/api/knowledge/documents"))
            assert len(after_plan) == len(before)

            call(
                base,
                scoped("/api/workflows"),
                method="POST",
                status=201,
                payload={
                    "workflow": ingest_workflow("phase15-manual", mode="manual"),
                    "expected_revision": None,
                },
            )
            queued = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={
                    "workflow_id": "phase15-manual",
                    "input": {
                        "topic": "manual",
                        "summary": "Manual ingest waits for operator approval.",
                    },
                },
            )
            waiting = None
            deadline = time.time() + 8
            while time.time() < deadline:
                waiting = call(base, f"/api/runs/{queued['run_id']}")
                states = {step["node_id"]: step["state"] for step in waiting["steps"]}
                if states.get("store") == "awaiting_approval":
                    break
                time.sleep(0.05)
            else:
                raise AssertionError(waiting)
            gated = call(base, scoped("/api/knowledge/documents"))
            assert not any(item["title"] == "Workflow note manual" for item in gated)
            call(
                base,
                f"/api/runs/{queued['run_id']}/steps/store/permission-approval",
                method="POST",
                payload={},
            )
            approved = wait_run(base, queued["run_id"], {"succeeded"})
            assert approved["state"] == "succeeded"
            after_manual = call(base, scoped("/api/knowledge/documents"))
            assert any(item["title"] == "Workflow note manual" for item in after_manual)

            call(
                base,
                scoped("/api/workflows"),
                method="POST",
                status=201,
                payload={
                    "workflow": ingest_workflow("phase15-live-ingest"),
                    "expected_revision": None,
                },
            )
            ingested = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={
                    "workflow_id": "phase15-live-ingest",
                    "input": {
                        "topic": "live",
                        "summary": "Live ingest writes a workspace knowledge document.",
                    },
                },
            )
            ingest_run = wait_run(base, ingested["run_id"], {"succeeded"})
            store_live = next(step for step in ingest_run["steps"] if step["node_id"] == "store")
            assert store_live["output"]["written"] is True
            assert store_live["output"]["chunk_count"] >= 1

            templates = call(base, "/api/workflow-templates")
            assert any(item["id"] == "rag-qa-knowledge-compare-arena" for item in templates)

            call(
                base,
                scoped("/api/knowledge/documents/studio-rag-notes"),
                method="DELETE",
                status=204,
            )
            remaining = call(base, scoped("/api/knowledge/documents"))
            assert not any(item["id"] == "studio-rag-notes" for item in remaining)
    print(json.dumps({"studio_phase15_api": "passed"}))


if __name__ == "__main__":
    main()
