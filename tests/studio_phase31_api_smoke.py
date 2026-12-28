"""Exercise expression preview, upstream fields, DLQ capture, replay, and error workflows."""

import json
import sqlite3
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

WORKSPACE = "phase31-lab"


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


def wait_run(base, run_id, wanted, timeout=16):
    deadline = time.time() + timeout
    run = None
    while time.time() < deadline:
        run = call(base, f"/api/runs/{run_id}")
        if run["state"] in wanted:
            return run
        time.sleep(0.05)
    raise AssertionError(run)


def publish(base, workflow, expected_revision=None, status=201):
    return call(
        base,
        scoped("/api/workflows"),
        method="POST",
        payload={"workflow": workflow, "expected_revision": expected_revision},
        status=status,
    )


def run_workflow(base, workflow_id, payload):
    queued = call(
        base,
        "/api/runs",
        method="POST",
        status=202,
        payload={"workflow_id": workflow_id, "input": payload},
    )
    return queued["run_id"], wait_run(base, queued["run_id"], {"succeeded", "failed", "dead_letter"})


def mapper_workflow():
    return {
        "schema_version": 26,
        "id": "phase31-mapper",
        "name": "Phase 31 mapper",
        "permission_mode": "full_access",
        "nodes": [
            {
                "id": "start",
                "kind": "trigger",
                "trigger": {"trigger_type": "manual"},
                "pin_enabled": True,
                "pinned_output": {"prompt": "Hello mapper", "topic": "dlq"},
            },
            {
                "id": "shape",
                "kind": "transform",
                "transform": {
                    "operation": "template",
                    "template": '{"reply":"{{start.prompt}}","topic":"{{input.topic}}"}',
                    "output_field": "transformed",
                },
            },
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "shape", "to_port": "main"}],
    }


def failing_workflow(workflow_id, error_workflow_id=None):
    workflow = {
        "schema_version": 14,
        "id": workflow_id,
        "name": workflow_id,
        "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {
                "id": "fetch",
                "kind": "http",
                "http": {
                    "method": "GET",
                    "url": "http://127.0.0.1:1/phase31-fail",
                    "timeout_ms": 1500,
                    "allow_private_hosts": True,
                },
            },
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "fetch", "to_port": "main"}],
    }
    if error_workflow_id:
        workflow["error_workflow_id"] = error_workflow_id
    return workflow


def succeeding_http_workflow(workflow_id):
    return {
        "schema_version": 14,
        "id": workflow_id,
        "name": workflow_id,
        "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {
                "id": "fetch",
                "kind": "http",
                "http": {
                    "method": "GET",
                    "url": "http://127.0.0.1:1/phase31-fail",
                    "timeout_ms": 1500,
                    "allow_private_hosts": True,
                },
            },
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "fetch", "to_port": "main"}],
    }


def recovery_workflow():
    return {
        "schema_version": 9,
        "id": "phase31-recover",
        "name": "Phase 31 recover",
        "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {"id": "mark", "kind": "set", "fields": {"handled": True}},
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "mark", "to_port": "main"}],
    }


def recursive_error_workflow():
    workflow = failing_workflow("phase31-error-loop", "phase31-error-loop")
    workflow["name"] = "Phase 31 error loop"
    return workflow


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        db = Path(tmp) / "phase31.sqlite"
        with launch(binary, db) as base:
            call(
                base,
                "/api/workspaces",
                method="POST",
                payload={"id": WORKSPACE, "name": "Phase 31 Lab"},
                status=201,
            )
            call(
                base,
                scoped("/api/variables"),
                method="POST",
                payload={
                    "id": "api-base",
                    "key": "API_BASE",
                    "value": "https://example.test",
                    "description": "Public base URL",
                },
                status=201,
            )

            publish(base, mapper_workflow())
            fields = call(base, scoped("/api/workflows/phase31-mapper/nodes/shape/upstream-fields"))
            assert fields["node_id"] == "shape", fields
            upstream_ids = {item["id"] for item in fields["upstream_nodes"]}
            assert "start" in upstream_ids, fields
            start = next(item for item in fields["upstream_nodes"] if item["id"] == "start")
            tokens = {item["token"] for item in start["fields"]}
            assert "{{start.prompt}}" in tokens or "{{input.prompt}}" in tokens, start
            assert any(item["token"] == "{{vars.API_BASE}}" for item in fields["workspace_variables"]), fields

            preview = call(
                base,
                "/api/expressions/preview",
                method="POST",
                payload={
                    "template": "Hello {{start.prompt}} via {{vars.API_BASE}} and {{vars.MISSING_VAR}}",
                    "workflow_id": "phase31-mapper",
                    "node_id": "shape",
                    "workspace_id": WORKSPACE,
                    "context": {"input": {"prompt": "Hello mapper", "topic": "dlq"}},
                },
            )
            assert "Hello mapper" in preview["rendered"], preview
            assert "https://example.test" in preview["rendered"], preview
            assert "start.prompt" in preview["resolved_tokens"] or "vars.API_BASE" in preview["resolved_tokens"], preview
            assert "vars.MISSING_VAR" in preview["unresolved_tokens"], preview

            masked = call(
                base,
                "/api/expressions/preview",
                method="POST",
                payload={
                    "template": "token={{vars.API_TOKEN}}",
                    "workspace_id": WORKSPACE,
                    "context": {"vars": {"API_TOKEN": "phase31-secret-value"}},
                },
            )
            assert "phase31-secret-value" not in json.dumps(masked), masked
            assert "***" in masked["rendered"], masked

            run_id, mapped = run_workflow(
                base, "phase31-mapper", {"prompt": "Hello mapper", "topic": "dlq"}
            )
            assert mapped["state"] == "succeeded", mapped
            shape = next(step for step in mapped["steps"] if step["node_id"] == "shape")
            assert shape["output"]["reply"] == "Hello mapper", shape

            publish(base, recovery_workflow())
            publish(base, failing_workflow("phase31-fail", "phase31-recover"))
            failed_id, failed = run_workflow(base, "phase31-fail", {"prompt": "boom"})
            assert failed["state"] == "dead_letter", failed

            listing = call(base, scoped("/api/dlq?status=open"))
            assert listing["open"] >= 1, listing
            entry = next(item for item in listing["entries"] if item["run_id"] == failed_id)
            assert entry["failed_node_id"] == "fetch", entry
            assert entry["source"] == "manual", entry
            detail = call(base, f"/api/dlq/{entry['id']}")
            assert detail["input_payload"]["prompt"] == "boom", detail
            assert "start" in detail["node_outputs"], detail

            recover_runs = call(base, "/api/workflows/phase31-recover/runs")
            assert recover_runs, recover_runs
            recovered = wait_run(base, recover_runs[0]["id"], {"succeeded", "dead_letter"})
            assert recovered["state"] == "succeeded", recovered
            assert recovered["input"].get("_reddington_error_handler") is True, recovered

            replay = call(
                base,
                f"/api/dlq/{entry['id']}/replay",
                method="POST",
                payload={"from_failed_node": False},
                timeout=20,
            )
            assert replay["ok"] is False, replay
            assert replay["run_id"] != failed_id, replay

            refused = call(
                base,
                f"/api/dlq/{entry['id']}/replay",
                method="POST",
                payload={
                    "from_failed_node": True,
                    "override_input": {"prompt": "retry"},
                },
                timeout=20,
                status=409,
            )
            assert "full replay" in refused["message"], refused

            retry = call(
                base,
                f"/api/dlq/{entry['id']}/replay",
                method="POST",
                payload={
                    "from_failed_node": False,
                    "override_input": {"prompt": "retry"},
                },
                timeout=20,
            )
            assert retry["run_id"], retry
            retried = wait_run(base, retry["run_id"], {"succeeded", "dead_letter", "failed"})
            start_step = next(step for step in retried["steps"] if step["node_id"] == "start")
            assert start_step["state"] == "succeeded", retried
            assert start_step["output"]["prompt"] == "retry", start_step

            dismissed = call(base, f"/api/dlq/{entry['id']}/dismiss", method="POST", payload={})
            assert dismissed["status"] == "dismissed", dismissed

            publish(base, recursive_error_workflow())
            loop_id, looped = run_workflow(base, "phase31-error-loop", {"prompt": "loop"})
            assert looped["state"] == "dead_letter", looped
            time.sleep(0.4)
            loop_runs = call(base, "/api/workflows/phase31-error-loop/runs")
            assert len(loop_runs) <= 3, loop_runs
            assert any(item["id"] == loop_id for item in loop_runs), loop_runs

            leftover = call(base, scoped("/api/dlq?workflow_id=phase31-fail"))
            target = next(item for item in leftover["entries"] if item["id"] == entry["id"])
            call(base, f"/api/dlq/{target['id']}", method="DELETE", status=204)

            encoded = json.dumps({"preview": preview, "dlq": listing, "masked": masked})
            for needle in ("sk-", "Bearer ", "phase31-secret-value"):
                assert needle not in encoded, encoded

            version = sqlite3.connect(db).execute("PRAGMA user_version").fetchone()[0]
            assert version == 73, version
            tables = {
                row[0]
                for row in sqlite3.connect(db).execute(
                    "SELECT name FROM sqlite_master WHERE type='table'"
                )
            }
            assert "dlq_entries" in tables, tables

    print(json.dumps({"studio_phase31_api": "passed"}))


if __name__ == "__main__":
    main()
