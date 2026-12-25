"""Exercise schema-21 guardrail nodes, policy dry-run, generate, costs, and budgets."""

import json
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

WORKSPACE = "phase23-lab"
SECRET = "sk-phase23-secret-token"
SAMPLE = (
    "Contact ana.silva@example.com, CPF 529.982.247-25, "
    "card 4111111111111111, token AKIAIOSFODNN7EXAMPLE, code ABC-99."
)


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


def guardrail_workflow(workflow_id, *, action="redact", blocked=None, required=None, permission_mode="full_access"):
    binding = {
        "redact_pii": True,
        "blocked_patterns": blocked or [],
        "required_patterns": required or [],
        "max_length": 4000,
        "action": action,
    }
    return {
        "schema_version": 21,
        "id": workflow_id,
        "name": "Phase 23 guardrail",
        "permission_mode": permission_mode,
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {"id": "filter", "kind": "guardrail", "guardrail": binding},
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "filter", "to_port": "main"}],
    }


def pinned_llm_workflow(workflow_id, provider_id):
    return {
        "schema_version": 21,
        "id": workflow_id,
        "name": "Phase 23 cost",
        "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {
                "id": "ask",
                "kind": "llm",
                "model": {
                    "provider_id": provider_id,
                    "prompt": "Summarize the workspace budget report for the operator.",
                },
                "pin_enabled": True,
                "pinned_output": {"reply": "Budget report summarized for the operator."},
            },
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "ask", "to_port": "main"}],
    }


def publish(base, workflow):
    call(
        base,
        scoped("/api/workflows"),
        method="POST",
        status=201,
        payload={"workflow": workflow, "expected_revision": None},
    )


def run_workflow(base, workflow_id, payload):
    queued = call(
        base,
        "/api/runs",
        method="POST",
        status=202,
        payload={"workflow_id": workflow_id, "input": payload},
    )
    return queued["run_id"], wait_run(base, queued["run_id"], {"succeeded", "dead_letter", "cancelled"})


def main():
    binary = test_binary()
    assert binary.exists(), f"missing test binary {binary}"
    with TemporaryDirectory() as tmp:
        db = Path(tmp) / "phase23.sqlite"
        with launch(binary, db) as base:
            call(
                base,
                "/api/workspaces",
                method="POST",
                status=201,
                payload={"id": WORKSPACE, "name": "Phase 23 Lab"},
            )

            dry = call(
                base,
                scoped("/api/nodes/guardrail/test"),
                method="POST",
                payload={
                    "text": SAMPLE,
                    "input": {"prompt": SAMPLE, "text": SAMPLE},
                    "redact_pii": True,
                    "blocked_patterns": ["ABC-\\d+"],
                    "required_patterns": [],
                    "action": "redact",
                },
            )
            assert dry["ok"] is True, dry
            encoded = json.dumps(dry)
            assert "[REDACTED_EMAIL]" in encoded, dry
            assert "[REDACTED_ID]" in encoded, dry
            assert "[REDACTED_CARD]" in encoded, dry
            assert "[REDACTED_SECRET]" in encoded, dry
            assert "ana.silva@example.com" not in encoded, dry
            assert_secret_hygiene(dry)

            publish(base, guardrail_workflow("phase23-redact", blocked=["ABC-\\d+"]))
            run_id, finished = run_workflow(
                base, "phase23-redact", {"prompt": SAMPLE, "text": SAMPLE}
            )
            assert finished["state"] == "succeeded", finished
            step = next(item for item in finished["steps"] if item["node_id"] == "filter")
            assert step["output"]["kind"] == "guardrail", step
            assert "[REDACTED_EMAIL]" in step["output"]["prompt"], step
            assert "[REDACTED_ID]" in step["output"]["prompt"], step
            assert "[REDACTED_CARD]" in step["output"]["prompt"], step
            assert "[REDACTED]" in step["output"]["prompt"], step
            timeline = call(base, f"/api/runs/{run_id}/timeline")
            kinds = [item["node_kind"] for item in timeline["steps"]]
            assert "guardrail" in kinds, timeline
            guard_step = next(item for item in timeline["steps"] if item["node_kind"] == "guardrail")
            assert "prompt_tokens" in guard_step, guard_step
            assert "estimated_cost_usd" in guard_step, guard_step
            assert_secret_hygiene(timeline)

            publish(base, guardrail_workflow("phase23-flag", action="flag", blocked=["ABC-\\d+"]))
            _, flagged = run_workflow(base, "phase23-flag", {"prompt": SAMPLE, "text": SAMPLE})
            assert flagged["state"] == "succeeded", flagged
            flag_step = next(item for item in flagged["steps"] if item["node_id"] == "filter")
            assert flag_step["output"]["flagged"] is True, flag_step
            assert flag_step["output"]["prompt"] == SAMPLE, flag_step
            assert any("blocked:" in item for item in flag_step["output"]["violations"]), flag_step

            publish(base, guardrail_workflow("phase23-block", action="block", blocked=["ABC-\\d+"]))
            _, blocked = run_workflow(base, "phase23-block", {"prompt": SAMPLE, "text": SAMPLE})
            assert blocked["state"] == "dead_letter", blocked

            planned = guardrail_workflow("phase23-plan")
            planned["nodes"][1]["permission_mode"] = "plan"
            publish(base, planned)
            _, planned = run_workflow(base, "phase23-plan", {"prompt": SAMPLE, "text": SAMPLE})
            assert planned["state"] == "succeeded", planned
            plan_step = next(item for item in planned["steps"] if item["node_id"] == "filter")
            assert plan_step["output"].get("planned") is True, plan_step

            bad = guardrail_workflow("phase23-bad-regex", blocked=["[unterminated"])
            preflight = call(
                base,
                "/api/workflows/preflight",
                method="POST",
                payload={"workspace_id": WORKSPACE, "graph": bad},
            )
            assert preflight["ok"] is False, preflight
            assert any(item["code"] == "invalid_guardrail_regex" for item in preflight["checks"]), preflight

            portuguese = call(
                base,
                "/api/workflows/generate",
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "prompt": "Mascarar PII e filtrar com política de privacidade",
                    "mode": "replace",
                },
            )
            assert portuguese["source"] == "planner", portuguese
            graph = portuguese["workflow"]
            assert graph["schema_version"] == 21, graph
            assert any(node["kind"] == "guardrail" for node in graph["nodes"]), graph
            assert_secret_hygiene(portuguese)

            english = call(
                base,
                "/api/workflows/generate",
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "prompt": "Add a guardrail to redact PII and apply a privacy policy filter",
                    "mode": "replace",
                },
            )
            english_graph = english["workflow"]
            assert english_graph["schema_version"] == 21, english_graph
            assert any(node["kind"] == "guardrail" for node in english_graph["nodes"]), english_graph

            templates = call(base, "/api/workflow-templates")
            assert any(item["id"] == "pii-safe-abliterated-pipeline" for item in templates)
            instantiated = call(
                base,
                scoped("/api/workflow-templates/pii-safe-abliterated-pipeline/instantiate"),
                method="POST",
                status=201,
                payload={},
            )
            created = instantiated["workflow"]["workflow"]
            assert created["schema_version"] == 21, created
            assert any(node["kind"] == "guardrail" for node in created["nodes"]), created

            providers = call(base, "/api/model-providers")
            local = next(item for item in providers if item["id"] == "llama-local")
            assert float(local.get("input_cost_per_1m") or 0) == 0.0, local
            call(
                base,
                "/api/model-providers",
                method="POST",
                status=201,
                payload={
                    "id": "phase23-cloud",
                    "name": "Phase 23 Cloud",
                    "kind": "openai_compatible",
                    "classification": "abliterated",
                    "locality": "cloud",
                    "model_id": "cloud-mini",
                    "base_url": "https://example.com/v1",
                    "api_key_env": "PHASE23_CLOUD_KEY",
                    "enabled": True,
                    "input_cost_per_1m": 10.0,
                    "output_cost_per_1m": 20.0,
                },
            )

            publish(base, pinned_llm_workflow("phase23-local-cost", "llama-local"))
            local_run_id, local_run = run_workflow(base, "phase23-local-cost", {"prompt": "hello local"})
            assert local_run["state"] == "succeeded", local_run
            local_timeline = call(base, f"/api/runs/{local_run_id}/timeline")
            local_step = next(item for item in local_timeline["steps"] if item["node_id"] == "ask")
            assert float(local_step.get("estimated_cost_usd") or 0) == 0.0, local_step

            publish(base, pinned_llm_workflow("phase23-cloud-cost", "phase23-cloud"))
            cloud_run_id, cloud_run = run_workflow(base, "phase23-cloud-cost", {"prompt": "hello cloud"})
            assert cloud_run["state"] == "succeeded", cloud_run
            cloud_timeline = call(base, f"/api/runs/{cloud_run_id}/timeline")
            cloud_step = next(item for item in cloud_timeline["steps"] if item["node_id"] == "ask")
            assert float(cloud_step.get("estimated_cost_usd") or 0) > 0.0, cloud_step
            assert int(cloud_step.get("prompt_tokens") or 0) > 0, cloud_step

            budget = call(base, f"/api/workspaces/{WORKSPACE}/budget")
            assert budget["workspace_id"] == WORKSPACE, budget
            costs = call(base, scoped("/api/analytics/costs"))
            assert costs["local_zero_cost_runs"] >= 1, costs
            assert costs["estimated_cost_usd"] > 0.0, costs
            assert any(item["key"] == "local" for item in costs["by_locality"]), costs
            assert any(item["key"] == "cloud" for item in costs["by_locality"]), costs

            warn = call(
                base,
                f"/api/workspaces/{WORKSPACE}/budget",
                method="PUT",
                payload={"monthly_limit_usd": costs["estimated_cost_usd"] * 1.1, "warn_at_pct": 50},
            )
            assert warn["monthly_limit_usd"] > 0, warn
            warned = call(base, scoped("/api/analytics/costs"))
            assert warned["budget_status"] == "warn", warned

            call(
                base,
                f"/api/workspaces/{WORKSPACE}/budget",
                method="PUT",
                payload={"monthly_limit_usd": max(costs["estimated_cost_usd"] / 2, 0.0000001), "warn_at_pct": 80},
            )
            exceeded = call(base, scoped("/api/analytics/costs"))
            assert exceeded["budget_status"] == "exceeded", exceeded
            assert_secret_hygiene(exceeded)


if __name__ == "__main__":
    main()
