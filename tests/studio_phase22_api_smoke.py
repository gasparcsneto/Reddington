"""Exercise schema-20 loop nodes, JSON output_schema validation, generate, and preflight."""

import json
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

WORKSPACE = "phase22-lab"
SECRET = "sk-phase22-secret-token"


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


def wait_run(base, run_id, wanted, timeout=16):
    deadline = time.time() + timeout
    run = None
    while time.time() < deadline:
        run = call(base, f"/api/runs/{run_id}")
        if run["state"] in wanted:
            return run
        time.sleep(0.05)
    raise AssertionError(run)


SAFE_SCRIPT = (
    "raw = input.get('item', {})\n"
    "try:\n"
    "    item = dict(raw)\n"
    "except (TypeError, ValueError):\n"
    "    item = {'id': raw}\n"
    "if item.get('fail'):\n"
    "    raise ValueError('bad item')\n"
    "result = {\n"
    "    'id': item.get('id'),\n"
    "    'index': input.get('index', 0),\n"
    "    'total': input.get('total', 0),\n"
    "}\n"
)


def loop_workflow(
    workflow_id,
    *,
    mode="sequential",
    action="template",
    max_iterations=25,
    continue_on_error=False,
    permission_mode="full_access",
):
    binding = {
        "items_path": "items",
        "item_var": "item",
        "mode": mode,
        "max_iterations": max_iterations,
        "action_kind": action,
        "continue_on_error": continue_on_error,
        "fallback_items": [{"id": "fallback", "text": "standalone"}],
    }
    if action == "template":
        binding["template"] = '{"id":"{{item.id}}","index":{{index}},"total":{{total}}}'
    if action == "code":
        binding["code"] = {"language": "python", "timeout_ms": 2000, "script": SAFE_SCRIPT}
    return {
        "schema_version": 20,
        "id": workflow_id,
        "name": "Phase 22 loop",
        "permission_mode": permission_mode,
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {"id": "each", "kind": "loop", "loop": binding},
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "each", "to_port": "main"}],
    }


def schema_workflow(workflow_id, pinned_reply, schema, repair=False):
    return {
        "schema_version": 20,
        "id": workflow_id,
        "name": "Phase 22 schema",
        "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {
                "id": "ask",
                "kind": "llm",
                "model": {"provider_id": "llama-local", "prompt": "Return JSON"},
                "output_schema": schema,
                "repair_on_invalid": repair,
                "pin_enabled": True,
                "pinned_output": {"reply": pinned_reply},
            },
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "ask", "to_port": "main"}],
    }


def main():
    binary = test_binary()
    assert binary.exists(), f"missing test binary {binary}"
    with TemporaryDirectory() as tmp:
        db = Path(tmp) / "phase22.sqlite"
        with launch(binary, db) as base:
            call(
                base,
                "/api/workspaces",
                method="POST",
                status=201,
                payload={"id": WORKSPACE, "name": "Phase 22 Lab"},
            )

            items = {
                "items": [
                    {"id": "a1", "text": "alpha"},
                    {"id": "b2", "text": "beta"},
                    {"id": "c3", "text": "gamma"},
                ]
            }

            call(
                base,
                scoped("/api/workflows"),
                method="POST",
                status=201,
                payload={
                    "workflow": loop_workflow("phase22-seq"),
                    "expected_revision": None,
                },
            )
            queued = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={"workflow_id": "phase22-seq", "input": items},
            )
            finished = wait_run(base, queued["run_id"], {"succeeded", "dead_letter", "cancelled"})
            assert finished["state"] == "succeeded", finished
            step = next(item for item in finished["steps"] if item["node_id"] == "each")
            assert step["output"]["kind"] == "loop", step
            assert step["output"]["processed"] == 3, step
            assert step["output"]["succeeded"] == 3, step
            assert step["output"]["results"][1]["output"]["id"] == "b2", step
            timeline = call(base, f"/api/runs/{queued['run_id']}/timeline")
            kinds = [item["node_kind"] for item in timeline["steps"]]
            assert "loop" in kinds, timeline
            loop_step = next(item for item in timeline["steps"] if item["node_kind"] == "loop")
            assert loop_step.get("results"), loop_step
            assert_secret_hygiene(timeline)

            call(
                base,
                scoped("/api/workflows"),
                method="POST",
                status=201,
                payload={
                    "workflow": loop_workflow(
                        "phase22-par",
                        mode="parallel",
                        action="code",
                    ),
                    "expected_revision": None,
                },
            )
            parallel = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={"workflow_id": "phase22-par", "input": items},
            )
            parallel_view = wait_run(
                base, parallel["run_id"], {"succeeded", "dead_letter", "cancelled"}
            )
            assert parallel_view["state"] == "succeeded", parallel_view
            parallel_step = next(
                item for item in parallel_view["steps"] if item["node_id"] == "each"
            )
            assert parallel_step["output"]["processed"] == 3, parallel_step
            assert parallel_step["output"]["results"][2]["output"]["index"] == 2, parallel_step

            call(
                base,
                scoped("/api/workflows"),
                method="POST",
                status=201,
                payload={
                    "workflow": loop_workflow("phase22-cap", max_iterations=2),
                    "expected_revision": None,
                },
            )
            capped = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={"workflow_id": "phase22-cap", "input": items},
            )
            capped_view = wait_run(base, capped["run_id"], {"succeeded", "dead_letter", "cancelled"})
            cap_step = next(item for item in capped_view["steps"] if item["node_id"] == "each")
            assert cap_step["output"]["items_total"] == 3, cap_step
            assert cap_step["output"]["processed"] == 2, cap_step
            assert cap_step["output"]["truncated"] is True, cap_step

            failing_items = {
                "items": [
                    {"id": "ok", "text": "keep"},
                    {"id": "bad", "fail": True},
                ]
            }
            call(
                base,
                scoped("/api/workflows"),
                method="POST",
                status=201,
                payload={
                    "workflow": loop_workflow(
                        "phase22-continue",
                        action="code",
                        continue_on_error=True,
                    ),
                    "expected_revision": None,
                },
            )
            continued = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={"workflow_id": "phase22-continue", "input": failing_items},
            )
            continued_view = wait_run(
                base, continued["run_id"], {"succeeded", "dead_letter", "cancelled"}
            )
            assert continued_view["state"] == "succeeded", continued_view
            continue_step = next(
                item for item in continued_view["steps"] if item["node_id"] == "each"
            )
            assert continue_step["output"]["failed"] == 1, continue_step
            assert continue_step["output"]["succeeded"] == 1, continue_step

            planned = loop_workflow("phase22-plan")
            planned["nodes"][1]["permission_mode"] = "plan"
            call(
                base,
                scoped("/api/workflows"),
                method="POST",
                status=201,
                payload={"workflow": planned, "expected_revision": None},
            )
            plan_run = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={"workflow_id": "phase22-plan", "input": items},
            )
            plan_view = wait_run(base, plan_run["run_id"], {"succeeded", "dead_letter", "cancelled"})
            plan_step = next(item for item in plan_view["steps"] if item["node_id"] == "each")
            assert plan_step["output"]["planned"] is True, plan_step
            assert plan_step["output"]["results"][0]["status"] == "planned", plan_step

            valid_schema = {
                "type": "object",
                "required": ["label", "score"],
                "properties": {
                    "label": {"type": "string"},
                    "score": {"type": "number"},
                },
            }
            call(
                base,
                scoped("/api/workflows"),
                method="POST",
                status=201,
                payload={
                    "workflow": schema_workflow(
                        "phase22-schema-ok",
                        '```json\n{"label":"ok","score":2}\n```',
                        valid_schema,
                    ),
                    "expected_revision": None,
                },
            )
            schema_ok = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={"workflow_id": "phase22-schema-ok", "input": {"prompt": "json"}},
            )
            schema_ok_view = wait_run(
                base, schema_ok["run_id"], {"succeeded", "dead_letter", "cancelled"}
            )
            ok_step = next(item for item in schema_ok_view["steps"] if item["node_id"] == "ask")
            assert ok_step["output"]["schema_valid"] is True, ok_step
            assert ok_step["output"]["parsed_json"]["label"] == "ok", ok_step
            timeline_ok = call(base, f"/api/runs/{schema_ok['run_id']}/timeline")
            ask_timeline = next(item for item in timeline_ok["steps"] if item["node_id"] == "ask")
            assert ask_timeline.get("schema_valid") is True, ask_timeline

            call(
                base,
                scoped("/api/workflows"),
                method="POST",
                status=201,
                payload={
                    "workflow": schema_workflow(
                        "phase22-schema-bad",
                        '{"label":1}',
                        valid_schema,
                    ),
                    "expected_revision": None,
                },
            )
            schema_bad = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={"workflow_id": "phase22-schema-bad", "input": {"prompt": "json"}},
            )
            schema_bad_view = wait_run(
                base, schema_bad["run_id"], {"succeeded", "dead_letter", "cancelled"}
            )
            bad_step = next(item for item in schema_bad_view["steps"] if item["node_id"] == "ask")
            assert bad_step["output"]["schema_valid"] is False, bad_step
            assert bad_step["output"]["validation_errors"], bad_step

            malformed = schema_workflow(
                "phase22-schema-malformed",
                '{"label":"ok"}',
                {"label": "uuid"},
            )
            preflight_fail = call(
                base,
                "/api/workflows/preflight",
                method="POST",
                payload={"workspace_id": WORKSPACE, "graph": malformed},
            )
            assert preflight_fail["ok"] is False, preflight_fail
            codes = {check["code"] for check in preflight_fail["checks"]}
            assert "malformed_output_schema" in codes, preflight_fail

            preflight_ok = call(
                base,
                "/api/workflows/preflight",
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "graph": loop_workflow("phase22-seq"),
                },
            )
            assert preflight_ok["ok"] is True, preflight_ok

            portuguese = call(
                base,
                "/api/workflows/generate",
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "prompt": "Para cada item, iterar e processar lista em lote",
                    "mode": "replace",
                },
            )
            assert portuguese["source"] == "planner", portuguese
            graph = portuguese["workflow"]
            assert graph["schema_version"] == 20, graph
            assert any(node["kind"] == "loop" for node in graph["nodes"]), graph
            assert_secret_hygiene(portuguese)

            english = call(
                base,
                "/api/workflows/generate",
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "prompt": "Loop over each item in the batch and map the list",
                    "mode": "replace",
                },
            )
            english_graph = english["workflow"]
            assert english_graph["schema_version"] == 20, english_graph
            assert any(node["kind"] == "loop" for node in english_graph["nodes"]), english_graph

            templates = call(base, "/api/workflow-templates")
            assert any(item["id"] == "batch-item-classifier-summarizer-loop" for item in templates)
            instantiated = call(
                base,
                scoped("/api/workflow-templates/batch-item-classifier-summarizer-loop/instantiate"),
                method="POST",
                status=201,
                payload={},
            )
            created = instantiated["workflow"]["workflow"]
            assert created["schema_version"] == 20, created
            assert any(node["kind"] == "loop" for node in created["nodes"]), created


if __name__ == "__main__":
    main()
