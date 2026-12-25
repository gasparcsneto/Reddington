"""Exercise workflow version history, structured diffs, restore, and node output pinning."""

import http.client
import json
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.parse import urlparse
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
        if isinstance(status, (list, tuple, set)):
            assert response.status in status, (path, response.status, status, raw)
        else:
            assert response.status == status, (path, response.status, status, raw)
        if not raw or response.headers.get_content_type() != "application/json":
            return raw
        return json.loads(raw)


def wait_run(base, run_id):
    for _ in range(200):
        view = call(base, f"/api/runs/{run_id}")
        if view["state"] in {"succeeded", "dead_letter", "cancelled"}:
            return view
        time.sleep(0.05)
    raise AssertionError(f"run {run_id} did not finish")


def read_sse(base, path, limit=24, timeout=6):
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
                if data.get("type") == "run_completed":
                    return events
    except TimeoutError:
        return events
    finally:
        conn.close()
    return events


def graph_v1():
    return {
        "schema_version": 13,
        "id": "phase12-history",
        "name": "Phase 12 history",
        "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "manual"},
            {"id": "shape", "kind": "set", "fields": {"stage": "one"}},
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "shape", "to_port": "main"}],
    }


def graph_v2():
    workflow = graph_v1()
    workflow["nodes"][1]["fields"] = {"stage": "two"}
    workflow["nodes"].append(
        {
            "id": "route",
            "kind": "switch",
            "switch": {
                "rules": [{"branch": "kept", "path": ["stage"], "op": "equals", "value": "two"}],
                "default_branch": "other",
            },
        }
    )
    workflow["edges"].append({"from": "shape", "from_port": "main", "to": "route", "to_port": "main"})
    return workflow


def pinned_workflow(*, pinned):
    ask = {
        "id": "ask",
        "kind": "llm",
        "model": {
            "provider_id": "llama-local",
            "prompt": "This live call must be skipped when pinned.",
            "output_field": "reply",
        },
    }
    if pinned:
        ask["pin_enabled"] = True
        ask["pinned_output"] = {"reply": "mocked-reply", "task": "plain", "source": "pin"}
    return {
        "schema_version": 13,
        "id": "phase12-pin",
        "name": "Phase 12 pin",
        "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "manual"},
            ask,
            {
                "id": "route",
                "kind": "switch",
                "switch": {
                    "rules": [{"branch": "plain", "path": ["task"], "op": "equals", "value": "plain"}],
                    "default_branch": "other",
                },
            },
            {
                "id": "store",
                "kind": "memory",
                "memory": {
                    "operation": "write",
                    "namespace": "studio",
                    "key": "pin-note",
                    "value": "from-pin",
                    "scope": "workspace",
                },
            },
        ],
        "edges": [
            {"from": "start", "from_port": "main", "to": "ask", "to_port": "main"},
            {"from": "ask", "from_port": "main", "to": "route", "to_port": "main"},
            {"from": "route", "from_port": "plain", "to": "store", "to_port": "main"},
        ],
    }


def main():
    binary = test_binary()
    with TemporaryDirectory() as directory:
        with launch(binary, Path(directory) / "phase12.sqlite") as base:
            first = call(
                base,
                "/api/workflows",
                method="POST",
                status=201,
                payload={"workflow": graph_v1(), "expected_revision": None, "version_note": "initial graph"},
            )
            assert first["revision"] == 1
            second = call(
                base,
                "/api/workflows",
                method="POST",
                status=201,
                payload={"workflow": graph_v2(), "expected_revision": 1, "version_note": "add switch"},
            )
            assert second["revision"] == 2

            versions = call(base, "/api/workflows/phase12-history/versions")
            assert [item["version"] for item in versions] == [2, 1], versions
            assert versions[0]["note"] == "add switch"
            assert versions[0]["node_count"] == 3
            assert versions[0]["edge_count"] == 2
            assert versions[1]["note"] == "initial graph"
            assert versions[1]["node_count"] == 2
            assert "graph_json" not in versions[0]

            diff = call(base, "/api/workflows/phase12-history/versions/1/diff?compare_to=current")
            added_ids = {node["id"] for node in diff["added_nodes"]}
            assert "route" in added_ids, diff
            assert diff["removed_nodes"] == []
            modified_ids = {node["id"] for node in diff["modified_nodes"]}
            assert "shape" in modified_ids, diff
            assert any(edge["to"] == "route" for edge in diff["added_edges"]), diff
            assert diff["removed_edges"] == []

            against_v2 = call(base, "/api/workflows/phase12-history/versions/1/diff?compare_to=2")
            assert against_v2["compare_to"] == "2"
            assert {node["id"] for node in against_v2["added_nodes"]} == {"route"}

            restored = call(
                base,
                "/api/workflows/phase12-history/versions/1/restore",
                method="POST",
                payload={},
            )
            assert restored["restored_from"] == 1
            assert restored["revision"]["revision"] == 3
            assert restored["version"]["note"] == "Restored from v1"
            live = call(base, "/api/workflows/phase12-history")
            assert [node["id"] for node in live["workflow"]["nodes"]] == ["start", "shape"]
            assert live["workflow"]["nodes"][1]["fields"]["stage"] == "one"
            history = call(base, "/api/workflows/phase12-history/versions")
            assert [item["version"] for item in history] == [3, 2, 1]
            assert history[0]["note"] == "Restored from v1"

            secret = pinned_workflow(pinned=True)
            secret["nodes"][1]["pinned_output"] = {"reply": "sk-secret-value"}
            call(
                base,
                "/api/workflows",
                method="POST",
                status=400,
                payload={"workflow": secret, "expected_revision": None},
            )

            saved = call(
                base,
                "/api/workflows",
                method="POST",
                status=201,
                payload={"workflow": pinned_workflow(pinned=True), "expected_revision": None},
            )
            plan = call(
                base,
                "/api/workflows/phase12-pin/plan",
                method="POST",
                payload={"revision": saved["revision"]},
            )
            pinned_steps = [node for node in plan["nodes"] if node["id"] == "ask"]
            assert pinned_steps and pinned_steps[0].get("pinned") is True, plan

            run = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={"workflow_id": "phase12-pin", "input": {"source": "phase12"}},
            )
            finished = wait_run(base, run["run_id"])
            assert finished["state"] == "succeeded", finished
            ask = next(step for step in finished["steps"] if step["node_id"] == "ask")
            assert ask["output"]["reply"] == "mocked-reply", ask
            assert ask["output"]["pinned"] is True, ask
            route = next(step for step in finished["steps"] if step["node_id"] == "route")
            assert route["output"]["task"] == "plain", route
            store = next(step for step in finished["steps"] if step["node_id"] == "store")
            assert store["state"] == "succeeded", store

            telemetry = call(base, f"/api/runs/{run['run_id']}/telemetry")
            ask_telemetry = next(node for node in telemetry["nodes"] if node["node_id"] == "ask")
            assert ask_telemetry["pinned"] is True, telemetry
            assert ask_telemetry["duration_ms"] == 0, telemetry

            events = read_sse(base, f"/api/runs/{run['run_id']}/events")
            pinned_events = [
                event
                for event in events
                if event.get("node_id") == "ask" and event.get("pinned") is True
            ]
            assert pinned_events, events
            assert any(event.get("duration_ms") == 0 for event in pinned_events), pinned_events

            unpinned = pinned_workflow(pinned=False)
            cleared = call(
                base,
                "/api/workflows",
                method="POST",
                status=201,
                payload={
                    "workflow": unpinned,
                    "expected_revision": saved["revision"],
                    "version_note": "unpin llm",
                },
            )
            live_pin = call(base, "/api/workflows/phase12-pin")
            ask_node = next(node for node in live_pin["workflow"]["nodes"] if node["id"] == "ask")
            assert ask_node.get("pin_enabled") in {None, False}
            assert "pinned_output" not in ask_node
            versions = call(base, "/api/workflows/phase12-pin/versions")
            assert versions[0]["note"] == "unpin llm"
            assert cleared["revision"] == saved["revision"] + 1


if __name__ == "__main__":
    main()
