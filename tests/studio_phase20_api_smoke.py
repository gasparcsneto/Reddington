"""Exercise schema-18 human_input pause/resume, generate synthesis, and workflow preflight."""

import json
import os
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

WORKSPACE = "phase20-lab"
SECRET = "sk-phase20-secret-token"
ENV_NAME = "PHASE20_PROVIDER_KEY"
MISSING_ENV = "PHASE20_MISSING_KEY"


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
    assert '"api_key"' not in encoded, encoded


def wait_run(base, run_id, wanted, timeout=12):
    deadline = time.time() + timeout
    run = None
    while time.time() < deadline:
        run = call(base, f"/api/runs/{run_id}")
        if run["state"] in wanted:
            return run
        time.sleep(0.05)
    raise AssertionError(run)


def human_workflow(workflow_id, permission_mode="full_access", pin=False):
    review = {
        "id": "review",
        "kind": "human_input",
        "human_input": {
            "title": "Review draft",
            "instructions": "Review {{input.prompt}} for {{vars.AUDIENCE}}",
            "require_decision": True,
            "on_reject": "continue",
            "fields": [
                {
                    "key": "notes",
                    "label": "Review notes",
                    "field_type": "textarea",
                    "required": True,
                },
                {
                    "key": "audience",
                    "label": "Audience",
                    "field_type": "select",
                    "required": True,
                    "options": ["internal", "public"],
                    "default_value": "internal",
                },
                {
                    "key": "publish",
                    "label": "Publish",
                    "field_type": "boolean",
                    "required": False,
                    "default_value": True,
                },
            ],
        },
    }
    if pin:
        review["pin_enabled"] = True
        review["pinned_output"] = {
            "decision": "approve",
            "values": {"notes": "pinned", "audience": "internal", "publish": True},
            "comment": "pinned",
            "responded_at": 1,
        }
    return {
        "schema_version": 18,
        "id": workflow_id,
        "name": "Phase 20 human input",
        "permission_mode": permission_mode,
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            review,
            {"id": "publish", "kind": "set", "fields": {"status": "published"}},
        ],
        "edges": [
            {"from": "start", "from_port": "main", "to": "review", "to_port": "main"},
            {"from": "review", "from_port": "main", "to": "publish", "to_port": "main"},
        ],
    }


def main():
    binary = test_binary()
    assert binary.exists(), f"missing test binary {binary}"
    os.environ.pop(MISSING_ENV, None)
    with TemporaryDirectory() as tmp:
        db = Path(tmp) / "phase20.sqlite"
        with launch(binary, db) as base:
            call(
                base,
                "/api/workspaces",
                method="POST",
                status=201,
                payload={"id": WORKSPACE, "name": "Phase 20 Lab"},
            )
            call(
                base,
                "/api/variables",
                method="POST",
                status=201,
                payload={
                    "id": "phase20-audience",
                    "workspace_id": WORKSPACE,
                    "key": "AUDIENCE",
                    "value": "internal",
                },
            )
            call(
                base,
                scoped("/api/workflows"),
                method="POST",
                status=201,
                payload={"workflow": human_workflow("phase20-review"), "expected_revision": None},
            )
            queued = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={"workflow_id": "phase20-review", "input": {"prompt": "draft note"}},
            )
            paused = wait_run(base, queued["run_id"], {"waiting_human", "succeeded", "dead_letter", "cancelled"})
            assert paused["state"] == "waiting_human", paused
            review_step = next(step for step in paused["steps"] if step["node_id"] == "review")
            assert review_step["state"] == "waiting_human", review_step
            tasks = call(base, scoped("/api/human-tasks?status=pending"))
            assert tasks, tasks
            task = next(item for item in tasks if item["run_id"] == queued["run_id"])
            assert task["status"] == "pending", task
            assert task["node_id"] == "review", task
            assert_secret_hygiene(tasks)
            responded = call(
                base,
                f"/api/human-tasks/{task['id']}/respond",
                method="POST",
                payload={
                    "decision": "approve",
                    "values": {"notes": "looks good", "audience": "public", "publish": True},
                    "comment": "ship it",
                },
            )
            assert responded["status"] == "responded", responded
            finished = wait_run(base, queued["run_id"], {"succeeded", "dead_letter", "cancelled"})
            assert finished["state"] == "succeeded", finished
            review_done = next(step for step in finished["steps"] if step["node_id"] == "review")
            assert review_done["output"]["decision"] == "approve", review_done
            assert review_done["output"]["values"]["notes"] == "looks good", review_done
            publish = next(step for step in finished["steps"] if step["node_id"] == "publish")
            assert publish["output"]["decision"] == "approve", publish
            assert publish["output"]["values"]["audience"] == "public", publish
            timeline = call(base, f"/api/runs/{queued['run_id']}/timeline")
            kinds = [step["node_kind"] for step in timeline["steps"]]
            assert "human_input" in kinds, timeline
            assert any(step["node_id"] == "publish" for step in timeline["steps"]), timeline
            assert_secret_hygiene(timeline)

            planned_workflow = human_workflow("phase20-plan")
            planned_workflow["nodes"][1]["permission_mode"] = "plan"
            call(
                base,
                scoped("/api/workflows"),
                method="POST",
                status=201,
                payload={
                    "workflow": planned_workflow,
                    "expected_revision": None,
                },
            )
            planned = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={"workflow_id": "phase20-plan", "input": {"prompt": "preview form"}},
            )
            plan_run = wait_run(base, planned["run_id"], {"succeeded", "dead_letter", "cancelled"})
            assert plan_run["state"] == "succeeded", plan_run
            plan_step = next(step for step in plan_run["steps"] if step["node_id"] == "review")
            assert plan_step["output"]["planned"] is True, plan_step
            assert plan_step["output"]["form_schema"]["fields"], plan_step
            pending = call(base, scoped("/api/human-tasks?status=pending"))
            assert not any(item["run_id"] == planned["run_id"] for item in pending), pending

            call(
                base,
                scoped("/api/workflows"),
                method="POST",
                status=201,
                payload={
                    "workflow": human_workflow("phase20-pin", pin=True),
                    "expected_revision": None,
                },
            )
            pinned = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={"workflow_id": "phase20-pin", "input": {"prompt": "pinned form"}},
            )
            pin_run = wait_run(base, pinned["run_id"], {"succeeded", "dead_letter", "cancelled"})
            assert pin_run["state"] == "succeeded", pin_run
            pin_step = next(step for step in pin_run["steps"] if step["node_id"] == "review")
            assert pin_step["output"]["pinned"] is True, pin_step
            pending = call(base, scoped("/api/human-tasks?status=pending"))
            assert not any(item["run_id"] == pinned["run_id"] for item in pending), pending

            portuguese = call(
                base,
                "/api/workflows/generate",
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "prompt": "Gere um rascunho com revisão humana e aprovação humana antes de publicar",
                    "mode": "replace",
                },
            )
            assert portuguese["source"] == "planner", portuguese
            graph = portuguese["workflow"]
            assert graph["schema_version"] == 18, graph
            assert any(node["kind"] == "human_input" for node in graph["nodes"]), graph
            assert_secret_hygiene(portuguese)

            english = call(
                base,
                "/api/workflows/generate",
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "prompt": "Draft a note with human input and review before publish",
                    "mode": "replace",
                },
            )
            english_graph = english["workflow"]
            assert english_graph["schema_version"] == 18, english_graph
            assert any(node["kind"] == "human_input" for node in english_graph["nodes"]), english_graph

            templates = call(base, "/api/workflow-templates")
            assert any(item["id"] == "human-reviewed-ai-draft-publish" for item in templates)

            broken = {
                "schema_version": 18,
                "id": "phase20-preflight",
                "name": "Phase 20 preflight",
                "permission_mode": "full_access",
                "nodes": [
                    {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                    {
                        "id": "ask",
                        "kind": "llm",
                        "model": {
                            "provider_id": "missing-provider",
                            "prompt": "Use {{vars.MISSING_VAR}}",
                        },
                    },
                    {
                        "id": "fetch",
                        "kind": "http",
                        "http": {
                            "method": "GET",
                            "url": "https://example.com/api",
                            "auth_env_var": MISSING_ENV,
                        },
                    },
                ],
                "edges": [
                    {"from": "start", "from_port": "main", "to": "ask", "to_port": "main"},
                    {"from": "ask", "from_port": "main", "to": "fetch", "to_port": "main"},
                ],
            }
            failed = call(
                base,
                "/api/workflows/preflight",
                method="POST",
                payload={"workspace_id": WORKSPACE, "graph": broken},
            )
            assert failed["ok"] is False, failed
            codes = {check["code"] for check in failed["checks"]}
            assert "missing_provider" in codes, failed
            assert "http_env_missing" in codes, failed
            assert "missing_variable" in codes, failed
            encoded = json.dumps(failed)
            assert SECRET not in encoded, encoded
            assert "sk-" not in encoded, encoded
            assert_secret_hygiene(failed)

            call(
                base,
                "/api/variables",
                method="POST",
                status=201,
                payload={
                    "id": "phase20-missing-var",
                    "workspace_id": WORKSPACE,
                    "key": "MISSING_VAR",
                    "value": "ready",
                },
            )
            fixed = {
                **broken,
                "nodes": [
                    broken["nodes"][0],
                    {
                        "id": "ask",
                        "kind": "llm",
                        "model": {
                            "provider_id": "llama-local",
                            "prompt": "Use {{vars.MISSING_VAR}}",
                        },
                    },
                    {
                        "id": "fetch",
                        "kind": "http",
                        "http": {
                            "method": "GET",
                            "url": "https://example.com/api",
                        },
                    },
                ],
            }
            passed = call(
                base,
                "/api/workflows/preflight",
                method="POST",
                payload={"workspace_id": WORKSPACE, "graph": fixed},
            )
            assert passed["ok"] is True, passed
            assert passed["summary"]["fail"] == 0, passed
            encoded = json.dumps(passed)
            assert SECRET not in encoded, encoded
            assert_secret_hygiene(passed)


if __name__ == "__main__":
    main()
