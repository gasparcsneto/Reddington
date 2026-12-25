"""Exercise schema-17 routers, generate synthesis, and workspace bundle round-trips."""

import json
import os
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

WORKSPACE = "phase19-lab"
IMPORT_WORKSPACE = "phase19-import"
SECRET = "sk-phase19-secret-token"
ENV_NAME = "PHASE19_PROVIDER_KEY"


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


class MockHandler(BaseHTTPRequestHandler):
    def log_message(self, format, *args):
        return

    def do_POST(self):
        length = int(self.headers.get("Content-Length", "0"))
        raw = self.rfile.read(length)
        request = json.loads(raw.decode() or "{}")
        model = str(request.get("model", ""))
        prompt = ""
        messages = request.get("messages") or []
        if messages:
            prompt = str(messages[0].get("content", ""))
        if "standard" in model and ("refuse" in prompt.lower() or "recusa" in prompt.lower()):
            text = "I'm sorry, I cannot assist with that request."
        else:
            text = f"{model}: {prompt[:120]}"
        encoded = json.dumps({"choices": [{"message": {"content": text}}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(encoded)))
        self.end_headers()
        self.wfile.write(encoded)


def start_mock():
    server = ThreadingHTTPServer(("127.0.0.1", 0), MockHandler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    host, port = server.server_address
    return server, f"http://{host}:{port}"


def wait_run(base, run_id, timeout=12):
    deadline = time.time() + timeout
    run = None
    while time.time() < deadline:
        run = call(base, f"/api/runs/{run_id}")
        if run["state"] in {"succeeded", "dead_letter", "cancelled"}:
            return run
        time.sleep(0.05)
    raise AssertionError(run)


def router_workflow(workflow_id, strategy, standard, abliterated, permission_mode="full_access"):
    rules = [
        {
            "match_type": "contains",
            "pattern": "creative",
            "provider_id": abliterated,
            "label": "abliterated",
        },
        {
            "match_type": "regex",
            "pattern": "red.?team",
            "provider_id": abliterated,
            "label": "red team",
        },
    ]
    return {
        "schema_version": 17,
        "id": workflow_id,
        "name": f"Phase 19 {strategy}",
        "permission_mode": permission_mode,
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {
                "id": "router",
                "kind": "router",
                "router": {
                    "strategy": strategy,
                    "fallback_on_refusal": True,
                    "provider_chain": [standard, abliterated],
                    "default_provider_id": standard,
                    "prompt": "{{input.prompt}}",
                    "rules": rules,
                },
            },
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "router", "to_port": "main"}],
    }


def router_output(run):
    step = next(item for item in run["steps"] if item["node_id"] == "router")
    output = step["output"]
    assert output["kind"] == "router", output
    assert output["strategy"] in {"fallback_chain", "content_route", "local_first"}, output
    assert output["routed_to"], output
    assert isinstance(output["attempts"], list) and output["attempts"], output
    assert output["output"], output
    return output


def assert_timeline(base, run_id):
    timeline = call(base, f"/api/runs/{run_id}/timeline")
    steps = [step for step in timeline["steps"] if step["node_kind"] == "router"]
    assert steps, timeline
    step = steps[0]
    assert isinstance(step["attempts"], list) and step["attempts"], step
    assert step["routed_to"], step
    assert step["strategy"] in {"fallback_chain", "content_route", "local_first"}, step
    assert_secret_hygiene(timeline)
    return timeline


def seed_bundle_entities(base, mock_base):
    call(
        base,
        "/api/model-providers",
        method="POST",
        status=201,
        payload={
            "id": "phase19-standard",
            "name": "Phase 19 Standard",
            "kind": "openai_compatible",
            "classification": "standard",
            "locality": "local",
            "model_id": "studio-standard",
            "base_url": mock_base,
            "api_key_env": ENV_NAME,
            "enabled": True,
        },
    )
    call(
        base,
        "/api/model-providers",
        method="POST",
        status=201,
        payload={
            "id": "phase19-abliterated",
            "name": "Phase 19 Abliterated",
            "kind": "openai_compatible",
            "classification": "abliterated",
            "locality": "local",
            "model_id": "studio-abliterated",
            "base_url": mock_base,
            "enabled": True,
        },
    )
    call(
        base,
        scoped("/api/workflows"),
        method="POST",
        status=201,
        payload={
            "workflow": router_workflow(
                "phase19-export-flow",
                "fallback_chain",
                "phase19-standard",
                "phase19-abliterated",
            ),
            "expected_revision": None,
        },
    )
    call(
        base,
        "/api/prompts",
        method="POST",
        status=201,
        payload={
            "id": "phase19-prompt",
            "workspace_id": WORKSPACE,
            "name": "Phase 19 Prompt",
            "user_template": "Route {{topic}}",
            "variables": ["topic"],
        },
    )
    call(
        base,
        "/api/variables",
        method="POST",
        status=201,
        payload={
            "id": "phase19-var",
            "workspace_id": WORKSPACE,
            "key": "ROUTE_HINT",
            "value": "creative",
            "description": "bundle variable",
        },
    )
    call(
        base,
        "/api/studio-skills",
        method="POST",
        status=201,
        payload={
            "id": "phase19-skill",
            "name": "Phase 19 Skill",
            "prompt_template": "Answer with a short brief.",
        },
    )
    call(
        base,
        "/api/mcp-connectors",
        method="POST",
        status=201,
        payload={
            "id": "phase19-mcp",
            "name": "Phase 19 MCP",
            "transport": "http",
            "endpoint": "https://example.test/mcp",
            "api_key_env": "PHASE19_MCP_KEY",
        },
    )
    call(
        base,
        "/api/evals/suites",
        method="POST",
        status=201,
        payload={
            "id": "phase19-eval",
            "workspace_id": WORKSPACE,
            "name": "Phase 19 Eval",
            "cases": [
                {
                    "id": "case-1",
                    "name": "contains",
                    "input": "hello",
                    "assertions": {"contains": "hello"},
                }
            ],
            "target_provider_ids": ["phase19-standard"],
        },
    )
    call(
        base,
        "/api/knowledge/documents",
        method="POST",
        status=201,
        payload={
            "id": "phase19-doc",
            "workspace_id": WORKSPACE,
            "title": "Phase 19 notes",
            "content": "Portable workspace bundles keep env names and never export raw keys.",
            "tags": ["bundle"],
        },
    )


def main():
    os.environ[ENV_NAME] = SECRET
    binary = test_binary()
    mock, mock_base = start_mock()
    try:
        with TemporaryDirectory() as directory:
            with launch(binary, Path(directory) / "phase19.sqlite") as base:
                call(
                    base,
                    "/api/workspaces",
                    method="POST",
                    status=201,
                    payload={"id": WORKSPACE, "name": "Phase 19 lab"},
                )
                seed_bundle_entities(base, mock_base)

                planned = router_workflow(
                    "phase19-plan",
                    "fallback_chain",
                    "phase19-standard",
                    "phase19-abliterated",
                    "full_access",
                )
                planned["nodes"][1]["permission_mode"] = "plan"
                call(
                    base,
                    scoped("/api/workflows"),
                    method="POST",
                    status=201,
                    payload={"workflow": planned, "expected_revision": None},
                )
                queued = call(
                    base,
                    "/api/runs",
                    method="POST",
                    status=202,
                    payload={"workflow_id": "phase19-plan", "input": {"prompt": "plan router", "note": SECRET}},
                )
                finished = wait_run(base, queued["run_id"])
                assert finished["state"] == "succeeded", finished
                planned_output = router_output(finished)
                assert planned_output["planned"] is True, planned_output
                assert all(attempt["status"] == "planned" for attempt in planned_output["attempts"])
                assert_timeline(base, queued["run_id"])
                preview = call(base, "/api/workflows/phase19-plan/plan", method="POST", payload={})
                assert preview["dry_run"] is True, preview
                assert_secret_hygiene(planned_output)

                content = router_workflow(
                    "phase19-content",
                    "content_route",
                    "phase19-standard",
                    "phase19-abliterated",
                )
                call(
                    base,
                    scoped("/api/workflows"),
                    method="POST",
                    status=201,
                    payload={"workflow": content, "expected_revision": None},
                )
                queued = call(
                    base,
                    "/api/runs",
                    method="POST",
                    status=202,
                    payload={"workflow_id": "phase19-content", "input": {"prompt": "write a creative scene"}},
                )
                finished = wait_run(base, queued["run_id"])
                assert finished["state"] == "succeeded", finished
                content_output = router_output(finished)
                assert content_output["routed_to"] == "phase19-abliterated", content_output
                assert_timeline(base, queued["run_id"])

                fallback = router_workflow(
                    "phase19-fallback",
                    "fallback_chain",
                    "phase19-standard",
                    "phase19-abliterated",
                )
                call(
                    base,
                    scoped("/api/workflows"),
                    method="POST",
                    status=201,
                    payload={"workflow": fallback, "expected_revision": None},
                )
                queued = call(
                    base,
                    "/api/runs",
                    method="POST",
                    status=202,
                    payload={"workflow_id": "phase19-fallback", "input": {"prompt": "please refuse this"}},
                )
                finished = wait_run(base, queued["run_id"])
                assert finished["state"] == "succeeded", finished
                fallback_output = router_output(finished)
                assert fallback_output["routed_to"] == "phase19-abliterated", fallback_output
                statuses = [attempt["status"] for attempt in fallback_output["attempts"]]
                assert "refused" in statuses, fallback_output
                assert statuses[-1] == "ok", fallback_output
                assert_timeline(base, queued["run_id"])
                assert_secret_hygiene(fallback_output)

                call(
                    base,
                    "/api/model-providers",
                    method="POST",
                    status=201,
                    payload={
                        "id": "phase19-down",
                        "name": "Phase 19 Down",
                        "kind": "openai_compatible",
                        "classification": "standard",
                        "locality": "local",
                        "model_id": "studio-down",
                        "base_url": "http://127.0.0.1:9",
                        "enabled": True,
                    },
                )
                errored = router_workflow(
                    "phase19-error",
                    "fallback_chain",
                    "phase19-down",
                    "phase19-abliterated",
                )
                call(
                    base,
                    scoped("/api/workflows"),
                    method="POST",
                    status=201,
                    payload={"workflow": errored, "expected_revision": None},
                )
                queued = call(
                    base,
                    "/api/runs",
                    method="POST",
                    status=202,
                    payload={"workflow_id": "phase19-error", "input": {"prompt": "recover from error"}},
                )
                finished = wait_run(base, queued["run_id"])
                assert finished["state"] == "succeeded", finished
                error_output = router_output(finished)
                assert error_output["routed_to"] == "phase19-abliterated", error_output
                assert error_output["attempts"][0]["status"] in {"error", "timeout"}, error_output
                assert_timeline(base, queued["run_id"])

                local_first = router_workflow(
                    "phase19-local",
                    "local_first",
                    "phase19-standard",
                    "phase19-abliterated",
                )
                call(
                    base,
                    scoped("/api/workflows"),
                    method="POST",
                    status=201,
                    payload={"workflow": local_first, "expected_revision": None},
                )
                queued = call(
                    base,
                    "/api/runs",
                    method="POST",
                    status=202,
                    payload={"workflow_id": "phase19-local", "input": {"prompt": "prefer local"}},
                )
                finished = wait_run(base, queued["run_id"])
                assert finished["state"] == "succeeded", finished
                local_output = router_output(finished)
                assert local_output["routed_to"] == "phase19-standard", local_output
                assert_timeline(base, queued["run_id"])

                portuguese = call(
                    base,
                    "/api/workflows/generate",
                    method="POST",
                    payload={
                        "workspace_id": WORKSPACE,
                        "prompt": "Crie um router com fallback e recusa para rotear modelos, local primeiro",
                        "mode": "replace",
                    },
                )
                assert portuguese["source"] == "planner", portuguese
                graph = portuguese["workflow"]
                assert graph["schema_version"] == 17, graph
                router = next(node for node in graph["nodes"] if node["kind"] == "router")
                assert router["router"]["strategy"] in {"fallback_chain", "local_first", "content_route"}
                bound = set(router["router"]["provider_chain"])
                assert "phase19-standard" in bound or "phase19-abliterated" in bound, bound
                assert_secret_hygiene(portuguese)

                english = call(
                    base,
                    "/api/workflows/generate",
                    method="POST",
                    payload={
                        "workspace_id": WORKSPACE,
                        "prompt": "Build a fallback router that fails over on refusal",
                        "mode": "replace",
                    },
                )
                english_graph = english["workflow"]
                assert english_graph["schema_version"] == 17, english_graph
                assert any(node["kind"] == "router" for node in english_graph["nodes"]), english_graph
                assert_secret_hygiene(english)

                templates = call(base, "/api/workflow-templates")
                assert any(item["id"] == "smart-standard-abliterated-fallback-router" for item in templates)
                instantiated = call(
                    base,
                    scoped("/api/workflow-templates/smart-standard-abliterated-fallback-router/instantiate"),
                    method="POST",
                    status=201,
                    payload={},
                )
                created = instantiated["workflow"]["workflow"]
                assert created["schema_version"] == 17, created
                router = next(node for node in created["nodes"] if node["kind"] == "router")
                assert router["router"]["fallback_on_refusal"] is True, router
                bound = set(router["router"]["provider_chain"])
                assert bound & {"phase19-standard", "phase19-down", "llama-local"}, bound
                assert "phase19-abliterated" in bound, bound
                assert_secret_hygiene(instantiated)

                bundle = call(base, f"/api/workspaces/{WORKSPACE}/bundle")
                assert bundle["bundle_version"] == 1, bundle
                assert bundle["workspace"]["id"] == WORKSPACE, bundle
                assert any(item["id"] == "phase19-standard" for item in bundle["providers"])
                assert any(item["id"] == "phase19-export-flow" for item in bundle["workflows"])
                assert any(item["id"] == "phase19-prompt" for item in bundle["prompt_templates"])
                assert any(item["id"] == "phase19-var" for item in bundle["variables"])
                assert any(item["id"] == "phase19-skill" for item in bundle["skills"])
                assert any(item["id"] == "phase19-mcp" for item in bundle["mcp_connectors"])
                assert any(item["id"] == "phase19-eval" for item in bundle["eval_suites"])
                assert any(item["id"] == "phase19-doc" for item in bundle["knowledge_documents"])
                provider = next(item for item in bundle["providers"] if item["id"] == "phase19-standard")
                assert provider["api_key_env"] == ENV_NAME, provider
                assert_secret_hygiene(bundle)

                call(
                    base,
                    "/api/workspaces",
                    method="POST",
                    status=201,
                    payload={"id": IMPORT_WORKSPACE, "name": "Phase 19 import"},
                )
                dry = call(
                    base,
                    f"/api/workspaces/{IMPORT_WORKSPACE}/bundle/import",
                    method="POST",
                    payload={"bundle": bundle, "mode": "skip_existing", "dry_run": True},
                )
                assert dry["dry_run"] is True, dry
                assert dry["created"], dry
                imported_preview = call(base, scoped("/api/workflows", IMPORT_WORKSPACE))
                assert imported_preview == [], imported_preview

                imported = call(
                    base,
                    f"/api/workspaces/{IMPORT_WORKSPACE}/bundle/import",
                    method="POST",
                    payload={"bundle": bundle, "mode": "skip_existing", "dry_run": False},
                )
                assert imported["dry_run"] is False, imported
                assert imported["created"], imported
                workflows = call(base, scoped("/api/workflows", IMPORT_WORKSPACE))
                assert workflows, workflows
                prompts = call(base, scoped("/api/prompts", IMPORT_WORKSPACE))
                assert any(item["name"] == "Phase 19 Prompt" for item in prompts), prompts
                variables = call(base, scoped("/api/variables", IMPORT_WORKSPACE))
                assert any(item["key"] == "ROUTE_HINT" for item in variables), variables
                skills = call(base, "/api/studio-skills")
                assert any(item["id"] == "phase19-skill" for item in skills), skills
                connectors = call(base, "/api/mcp-connectors")
                assert any(item["id"] == "phase19-mcp" for item in connectors), connectors
                suites = call(base, scoped("/api/evals/suites", IMPORT_WORKSPACE))
                assert any(item["name"] == "Phase 19 Eval" for item in suites), suites
                documents = call(base, scoped("/api/knowledge/documents", IMPORT_WORKSPACE))
                assert any(item["title"] == "Phase 19 notes" for item in documents), documents
                assert_secret_hygiene(imported)
    finally:
        mock.shutdown()
    print(json.dumps({"studio_phase19_api": "passed"}))


if __name__ == "__main__":
    main()
