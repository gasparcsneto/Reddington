"""Exercise Phase 30 system health, self-check, and a consolidated schema-26 workflow."""

import json
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, max_schema, test_binary

WORKSPACE = "phase30-lab"
PAGE = """<!doctype html>
<html>
  <head><title>Phase 30 Digest</title></head>
  <body>
    <article>
      <h1>Studio Consolidation</h1>
      <p>Inline HTML feeds cache, guardrail, data table, and notify nodes.</p>
    </article>
  </body>
</html>
"""
NODE_KINDS = [
    "agent",
    "batch",
    "cache",
    "checkpoint",
    "code",
    "compare",
    "condition",
    "crew",
    "data_table",
    "guardrail",
    "http",
    "human_input",
    "join",
    "knowledge",
    "llm",
    "loop",
    "mcp_pure",
    "media",
    "memory",
    "notify",
    "router",
    "set",
    "subworkflow",
    "switch",
    "transform",
    "trigger",
    "wait",
    "web_extract",
]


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


def assert_no_secrets(payload):
    encoded = json.dumps(payload)
    for needle in ("sk-", "Bearer ", "Authorization:", "OPENAI_API_KEY=sk"):
        assert needle not in encoded, encoded


def consolidation_workflow():
    return {
        "schema_version": 26,
        "id": "phase30-consolidate",
        "name": "Phase 30 consolidation",
        "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {
                "id": "reader",
                "kind": "web_extract",
                "web_extract": {
                    "html_input": PAGE,
                    "mode": "markdown",
                    "max_chars": 12000,
                    "timeout_s": 12,
                },
            },
            {
                "id": "store",
                "kind": "cache",
                "cache": {
                    "mode": "set",
                    "namespace": "phase30",
                    "key_template": "{{input.title}}",
                    "value_template": "{{input.markdown}}",
                    "ttl_seconds": 3600,
                },
            },
            {
                "id": "safe",
                "kind": "guardrail",
                "guardrail": {"redact_pii": True, "action": "redact"},
            },
            {
                "id": "crm",
                "kind": "data_table",
                "data_table": {
                    "table_name": "phase30_crm",
                    "operation": "upsert",
                    "key_field": "title",
                    "record_template": {
                        "title": "{{input.title}}",
                        "url": "{{input.url}}",
                        "summary": "{{input.markdown}}",
                    },
                    "auto_create": True,
                    "limit": 50,
                },
            },
            {
                "id": "alert",
                "kind": "notify",
                "notify": {
                    "channel": "in_app",
                    "title": "Phase 30 saved",
                    "message": "Stored {{table_name}} · {{count}} row",
                    "severity": "success",
                    "dry_run": True,
                },
            },
        ],
        "edges": [
            {"from": "start", "from_port": "main", "to": "reader", "to_port": "main"},
            {"from": "reader", "from_port": "main", "to": "store", "to_port": "main"},
            {"from": "store", "from_port": "main", "to": "safe", "to_port": "main"},
            {"from": "safe", "from_port": "main", "to": "crm", "to_port": "main"},
            {"from": "crm", "from_port": "main", "to": "alert", "to_port": "main"},
        ],
    }


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        db = Path(tmp) / "phase30.sqlite"
        with launch(binary, db) as base:
            call(
                base,
                "/api/workspaces",
                method="POST",
                status=201,
                payload={"id": WORKSPACE, "name": "Phase 30 Lab"},
            )

            health = call(base, "/api/system/health")
            assert health["status"] == "ok", health
            assert health["schema_version"] == max_schema(), health
            assert health["studio_phase"] == 35, health
            assert health["node_kinds"] == NODE_KINDS, health
            assert health["node_kind_count"] == 28, health
            templates = call(base, "/api/workflow-templates")
            assert health["templates_count"] == len(templates), (health, len(templates))
            assert health["providers"]["total"] >= 1, health
            assert health["providers"]["standard"] >= 1, health
            assert health["providers"]["local"] >= 1, health
            assert health["database"]["ok"] is True, health
            assert health["database"]["size_bytes"] > 0, health
            assert health["database"]["tables_count"] > 0, health
            assert health["database"]["workspaces_count"] >= 1, health
            assert "python_version" in health["runtime"], health
            assert health["runtime"]["rust_binary_present"] is True, health
            assert "scheduler_active" in health["runtime"], health
            assert_no_secrets(health)
            for entry in health.get("env", []):
                assert set(entry) <= {"name", "configured"}, entry
                assert "value" not in entry

            started = time.time()
            check = call(base, "/api/system/self-check", method="POST", payload={})
            elapsed_ms = (time.time() - started) * 1000
            assert check["ok"] is True, check
            names = {item["name"] for item in check["checks"]}
            assert names >= {"database_read", "database_write", "starter_templates", "node_registry"}, check
            assert all(item["ok"] for item in check["checks"]), check
            assert elapsed_ms < 500 or all(item["duration_ms"] < 500 for item in check["checks"]), check
            template_check = next(item for item in check["checks"] if item["name"] == "starter_templates")
            assert f"schema {max_schema()}" in template_check["detail"], template_check
            assert_no_secrets(check)

            workflow = consolidation_workflow()
            publish(base, workflow)
            run_id, ran = run_workflow(
                base,
                "phase30-consolidate",
                {"url": "https://example.com/phase30", "title": "Phase 30 Digest"},
            )
            assert ran["state"] == "succeeded", ran
            kinds = {step["node_id"]: step for step in ran["steps"]}
            assert kinds["reader"]["output"]["ok"] is True, kinds["reader"]
            assert kinds["store"]["output"]["status"] == "stored", kinds["store"]
            assert kinds["safe"]["output"]["kind"] == "guardrail", kinds["safe"]
            assert kinds["crm"]["output"]["ok"] is True, kinds["crm"]
            notify = kinds["alert"]["output"]
            assert notify["status"] == "delivered", notify
            assert notify["channel"] == "in_app", notify

            history = call(base, scoped("/api/runs/history?limit=20"))
            items = history["runs"] if isinstance(history, dict) else history
            assert any(item.get("run_id") == run_id or item.get("id") == run_id for item in items), history

            profile = call(base, f"/api/runs/{run_id}/profile")
            assert profile["run_id"] == run_id, profile
            assert profile["node_count"] >= 5, profile
            assert profile["nodes"], profile

            timeline = call(base, f"/api/runs/{run_id}/timeline")
            assert timeline["steps"], timeline
            assert len(timeline["steps"]) >= 5, timeline

            health_after = call(base, "/api/system/health")
            assert health_after["database"]["workflows_count"] >= 1, health_after
            assert health_after["database"]["runs_count"] >= 1, health_after
            assert health_after["database"]["cache_entries_count"] >= 1, health_after
            assert health_after["database"]["data_tables_count"] >= 1, health_after
            assert_no_secrets(health_after)


if __name__ == "__main__":
    main()
