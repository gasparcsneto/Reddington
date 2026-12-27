"""Exercise schema-24 cache nodes, workspace TTL cache APIs, and run profiles."""

import json
import sqlite3
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

WORKSPACE = "phase27-lab"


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


def publish(base, workflow):
    return call(
        base,
        scoped("/api/workflows"),
        method="POST",
        payload={"workflow": workflow, "expected_revision": None},
        status=201,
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


def cache_workflow(workflow_id, cache, schema=24):
    return {
        "schema_version": schema,
        "id": workflow_id,
        "name": "Phase 27 cache",
        "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {"id": "cache", "kind": "cache", "cache": cache},
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "cache", "to_port": "main"}],
    }


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        db = Path(tmp) / "phase27.sqlite"
        with launch(binary, db) as base:
            call(
                base,
                "/api/workspaces",
                method="POST",
                status=201,
                payload={"id": WORKSPACE, "name": "Phase 27 Lab"},
            )

            stored = call(
                base,
                scoped("/api/nodes/cache/test"),
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "apply": True,
                    "mode": "set",
                    "namespace": "phase27",
                    "key_template": "{{input.query}}",
                    "value_template": "{{input.reply}}",
                    "ttl_seconds": 3600,
                    "input": {"query": "alpha", "reply": "cached-alpha"},
                },
            )
            assert stored["status"] == "stored", stored
            assert stored["cache_key"] == "alpha", stored

            hit = call(
                base,
                scoped("/api/nodes/cache/test"),
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "apply": True,
                    "mode": "get",
                    "namespace": "phase27",
                    "key_template": "{{input.query}}",
                    "ttl_seconds": 3600,
                    "input": {"query": "alpha"},
                },
            )
            assert hit["hit"] is True, hit
            assert hit["status"] == "hit", hit
            assert hit["hit_count"] == 1, hit
            assert hit["cost_usd"] == 0.0, hit
            assert hit["value"] == "cached-alpha", hit

            hit_again = call(
                base,
                scoped("/api/nodes/cache/test"),
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "apply": True,
                    "mode": "get",
                    "namespace": "phase27",
                    "key_template": "{{input.query}}",
                    "ttl_seconds": 3600,
                    "input": {"query": "alpha"},
                },
            )
            assert hit_again["hit_count"] == 2, hit_again

            miss = call(
                base,
                scoped("/api/nodes/cache/test"),
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "apply": True,
                    "mode": "get",
                    "namespace": "phase27",
                    "key_template": "{{input.query}}",
                    "ttl_seconds": 3600,
                    "input": {"query": "missing"},
                },
            )
            assert miss["hit"] is False, miss
            assert miss["status"] == "miss", miss
            assert miss["value"] is None, miss

            listed = call(base, scoped("/api/cache?namespace=phase27"))
            assert listed["total_entries"] >= 1, listed
            assert listed["total_hits"] >= 2, listed
            entry = next(item for item in listed["entries"] if item["cache_key"] == "alpha")
            assert entry["hit_count"] >= 2, entry
            assert entry["ttl_remaining_s"] is None or entry["ttl_remaining_s"] > 0, entry
            assert "cached-alpha" in (entry.get("value_preview") or json.dumps(entry.get("value"))), entry

            searched = call(base, scoped("/api/cache?q=alpha"))
            assert any(item["cache_key"] == "alpha" for item in searched["entries"]), searched

            publish(
                base,
                cache_workflow(
                    "phase27-set-get",
                    {
                        "mode": "set",
                        "namespace": "runs",
                        "key_template": "{{input.query}}",
                        "value_template": "{{input.reply}}",
                        "ttl_seconds": 3600,
                    },
                ),
            )
            _, stored_run = run_workflow(
                base, "phase27-set-get", {"query": "run-key", "reply": "from-run"}
            )
            assert stored_run["state"] == "succeeded", stored_run
            set_step = next(step for step in stored_run["steps"] if step["node_id"] == "cache")
            assert set_step["output"]["status"] == "stored", set_step

            publish(
                base,
                cache_workflow(
                    "phase27-get",
                    {
                        "mode": "get",
                        "namespace": "runs",
                        "key_template": "{{input.query}}",
                        "ttl_seconds": 3600,
                    },
                ),
            )
            get_id, got = run_workflow(base, "phase27-get", {"query": "run-key"})
            assert got["state"] == "succeeded", got
            get_step = next(step for step in got["steps"] if step["node_id"] == "cache")
            assert get_step["output"]["hit"] is True, get_step
            assert get_step["output"]["cost_usd"] == 0.0, get_step

            publish(
                base,
                cache_workflow(
                    "phase27-expire",
                    {
                        "mode": "set",
                        "namespace": "ttl",
                        "key_template": "{{input.query}}",
                        "value_template": "{{input.reply}}",
                        "ttl_seconds": 1,
                    },
                ),
            )
            _, expired_set = run_workflow(
                base, "phase27-expire", {"query": "soon", "reply": "ephemeral"}
            )
            assert expired_set["state"] == "succeeded", expired_set
            time.sleep(1.2)
            publish(
                base,
                cache_workflow(
                    "phase27-expire-get",
                    {
                        "mode": "get",
                        "namespace": "ttl",
                        "key_template": "{{input.query}}",
                        "ttl_seconds": 1,
                    },
                ),
            )
            _, expired_get = run_workflow(base, "phase27-expire-get", {"query": "soon"})
            expire_step = next(step for step in expired_get["steps"] if step["node_id"] == "cache")
            assert expire_step["output"]["status"] == "miss", expire_step

            publish(
                base,
                cache_workflow(
                    "phase27-invalidate",
                    {
                        "mode": "invalidate",
                        "namespace": "runs",
                        "key_template": "{{input.query}}",
                        "ttl_seconds": 3600,
                    },
                ),
            )
            _, invalidated = run_workflow(base, "phase27-invalidate", {"query": "run-key"})
            inv_step = next(step for step in invalidated["steps"] if step["node_id"] == "cache")
            assert inv_step["output"]["status"] == "invalidated", inv_step
            assert inv_step["output"]["invalidated"] >= 1, inv_step

            remaining = call(base, scoped("/api/cache?namespace=phase27"))
            victim = remaining["entries"][0]
            deleted = call(base, f"/api/cache/{victim['id']}", method="DELETE")
            assert deleted["id"] == victim["id"], deleted
            after_delete = call(base, scoped("/api/cache?namespace=phase27"))
            assert all(item["id"] != victim["id"] for item in after_delete["entries"]), after_delete

            templates = call(base, "/api/workflow-templates")
            assert any(item["id"] == "cached-smart-ai-pipeline" for item in templates)
            instantiated = call(
                base,
                scoped("/api/workflow-templates/cached-smart-ai-pipeline/instantiate"),
                method="POST",
                status=201,
                payload={},
            )
            created = instantiated["workflow"]["workflow"]
            assert created["schema_version"] == 24, created
            workflow_id = created["id"]
            first_id, first = run_workflow(base, workflow_id, {"query": "repeat-me"})
            assert first["state"] == "succeeded", first
            lookup = next(step for step in first["steps"] if step["node_id"] == "lookup")
            assert lookup["output"]["status"] == "miss", lookup
            store = next(step for step in first["steps"] if step["node_id"] == "store")
            assert store["output"]["status"] == "stored", store

            second_id, second = run_workflow(base, workflow_id, {"query": "repeat-me"})
            assert second["state"] == "succeeded", second
            lookup2 = next(step for step in second["steps"] if step["node_id"] == "lookup")
            assert lookup2["output"]["hit"] is True, lookup2
            assert lookup2["output"]["status"] == "hit", lookup2
            assert lookup2["output"]["cost_usd"] == 0.0, lookup2

            profile = call(base, f"/api/runs/{second_id}/profile")
            assert profile["run_id"] == second_id, profile
            assert profile["cache_hits"] >= 1, profile
            assert profile["node_count"] >= 1, profile
            assert profile["top_bottlenecks"], profile
            assert len(profile["top_bottlenecks"]) <= 3, profile
            heats = {node["heat"] for node in profile["nodes"]}
            assert heats <= {"fast", "moderate", "bottleneck"}, profile
            lookup_profile = next(node for node in profile["nodes"] if node["node_id"] == "lookup")
            assert lookup_profile["cache_status"] == "hit", lookup_profile
            assert lookup_profile["heat"] == "fast", lookup_profile
            assert "duration_pct" in lookup_profile, lookup_profile
            first_profile = call(base, f"/api/runs/{first_id}/profile")
            assert first_profile["cache_misses"] >= 1, first_profile
            pct_sum = sum(node["duration_pct"] for node in first_profile["nodes"])
            assert pct_sum == 0 or 90 <= pct_sum <= 110, first_profile

            generated = call(
                base,
                "/api/workflows/generate",
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "prompt": "Cache the model reply with a TTL and show profiler bottlenecks",
                    "mode": "replace",
                },
            )
            assert any(node["kind"] == "cache" for node in generated["workflow"]["nodes"]), generated
            generated_pt = call(
                base,
                "/api/workflows/generate",
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "prompt": "Quero memorizar resposta e ver o gargalo no profiler",
                    "mode": "replace",
                },
            )
            assert any(node["kind"] == "cache" for node in generated_pt["workflow"]["nodes"]), generated_pt

            schema23 = {
                "schema_version": 23,
                "id": "phase27-legacy-notify",
                "name": "Legacy notify",
                "permission_mode": "full_access",
                "nodes": [
                    {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                    {
                        "id": "alert",
                        "kind": "notify",
                        "notify": {
                            "channel": "in_app",
                            "title": "Legacy",
                            "message": "still valid",
                            "severity": "info",
                            "dry_run": True,
                        },
                    },
                ],
                "edges": [{"from": "start", "from_port": "main", "to": "alert", "to_port": "main"}],
            }
            publish(base, schema23)

            cleared = call(
                base,
                "/api/cache/clear",
                method="POST",
                payload={"workspace_id": WORKSPACE, "namespace": "smart-ai"},
            )
            assert cleared["ok"] is True, cleared
            leftover = call(base, scoped("/api/cache?namespace=smart-ai"))
            assert leftover["total_entries"] == 0, leftover

        version = sqlite3.connect(db).execute("PRAGMA user_version").fetchone()[0]
        assert version == 65, version
        tables = {
            row[0]
            for row in sqlite3.connect(db).execute(
                "SELECT name FROM sqlite_master WHERE type='table'"
            )
        }
        assert "workspace_cache" in tables, tables


if __name__ == "__main__":
    main()
