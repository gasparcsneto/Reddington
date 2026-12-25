"""Exercise schema-16 crew orchestration, transcripts, generation, and templates."""

import json
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

WORKSPACE = "phase18-lab"
SECRET = "sk-phase18-secret-token"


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


def crew_workflow(workflow_id, mode, standard, abliterated, permission_mode="full_access"):
    return {
        "schema_version": 16,
        "id": workflow_id,
        "name": f"Phase 18 {mode}",
        "permission_mode": permission_mode,
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {
                "id": "crew",
                "kind": "crew",
                "crew": {
                    "mode": mode,
                    "rounds": 2,
                    "task_prompt": "Crew task: {{input.prompt}}",
                    "members": [
                        {
                            "id": "researcher",
                            "name": "Researcher",
                            "role": "Researcher",
                            "provider_id": standard,
                            "system_prompt": "Research the task.",
                        },
                        {
                            "id": "critic",
                            "name": "Red-Team Critic",
                            "role": "Critic",
                            "provider_id": abliterated,
                            "system_prompt": "Critique the research.",
                        },
                        {
                            "id": "synthesizer",
                            "name": "Synthesizer",
                            "role": "Synthesizer",
                            "provider_id": standard,
                            "system_prompt": "Synthesize the crew result.",
                        },
                    ],
                },
            },
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "crew", "to_port": "main"}],
    }


def crew_output(run):
    step = next(item for item in run["steps"] if item["node_id"] == "crew")
    output = step["output"]
    assert output["kind"] == "crew", output
    assert output["mode"] in {"sequential", "parallel_merge", "debate"}, output
    assert isinstance(output["transcript"], list) and output["transcript"], output
    assert output["final_output"], output
    assert output["members_ran"], output
    assert output["handoffs"] == len(output["transcript"]), output
    turns = [item["turn"] for item in output["transcript"]]
    assert turns == list(range(1, len(turns) + 1)), turns
    return output


def assert_timeline(base, run_id):
    timeline = call(base, f"/api/runs/{run_id}/timeline")
    crew_steps = [step for step in timeline["steps"] if step["node_kind"] == "crew"]
    assert crew_steps, timeline
    step = crew_steps[0]
    assert isinstance(step["transcript"], list) and step["transcript"], step
    assert step["transcript"][0]["member_id"], step["transcript"][0]
    assert step["crew_mode"] in {"sequential", "parallel_merge", "debate"}, step
    assert step["final_output"], step
    assert_secret_hygiene(timeline)
    return timeline


def main():
    binary = test_binary()
    mock, mock_base = start_mock()
    try:
        with TemporaryDirectory() as directory:
            with launch(binary, Path(directory) / "phase18.sqlite") as base:
                call(
                    base,
                    "/api/workspaces",
                    method="POST",
                    status=201,
                    payload={"id": WORKSPACE, "name": "Phase 18 lab"},
                )
                call(
                    base,
                    "/api/model-providers",
                    method="POST",
                    status=201,
                    payload={
                        "id": "phase18-standard",
                        "name": "Phase 18 Standard",
                        "kind": "openai_compatible",
                        "classification": "standard",
                        "locality": "local",
                        "model_id": "studio-standard",
                        "base_url": mock_base,
                        "enabled": True,
                    },
                )
                call(
                    base,
                    "/api/model-providers",
                    method="POST",
                    status=201,
                    payload={
                        "id": "phase18-abliterated",
                        "name": "Phase 18 Abliterated",
                        "kind": "openai_compatible",
                        "classification": "abliterated",
                        "locality": "local",
                        "model_id": "studio-abliterated",
                        "base_url": mock_base,
                        "enabled": True,
                    },
                )

                planned = crew_workflow(
                    "phase18-plan",
                    "debate",
                    "phase18-standard",
                    "phase18-abliterated",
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
                    payload={"workflow_id": "phase18-plan", "input": {"prompt": "plan crew", "note": SECRET}},
                )
                finished = wait_run(base, queued["run_id"])
                assert finished["state"] == "succeeded", finished
                planned_output = crew_output(finished)
                assert planned_output["planned"] is True, planned_output
                assert planned_output["mode"] == "debate", planned_output
                assert all(turn["status"] == "planned" for turn in planned_output["transcript"])
                assert_timeline(base, queued["run_id"])
                preview = call(
                    base,
                    "/api/workflows/phase18-plan/plan",
                    method="POST",
                    payload={},
                )
                assert preview["dry_run"] is True, preview
                assert_secret_hygiene(planned_output)

                for mode in ("sequential", "parallel_merge", "debate"):
                    workflow_id = f"phase18-{mode.replace('_', '-')}"
                    workflow = crew_workflow(
                        workflow_id, mode, "phase18-standard", "phase18-abliterated"
                    )
                    call(
                        base,
                        scoped("/api/workflows"),
                        method="POST",
                        status=201,
                        payload={"workflow": workflow, "expected_revision": None},
                    )
                    queued = call(
                        base,
                        "/api/runs",
                        method="POST",
                        status=202,
                        payload={
                            "workflow_id": workflow_id,
                            "input": {"prompt": f"{mode} crew", "note": SECRET},
                        },
                    )
                    finished = wait_run(base, queued["run_id"])
                    assert finished["state"] == "succeeded", finished
                    output = crew_output(finished)
                    assert output["mode"] == mode, output
                    assert output.get("planned") is not True, output
                    member_ids = [turn["member_id"] for turn in output["transcript"]]
                    if mode == "sequential":
                        assert member_ids[:3] == ["researcher", "critic", "synthesizer"], member_ids
                    if mode == "parallel_merge":
                        assert member_ids[-1] == "synthesizer", member_ids
                        assert set(member_ids[:-1]) == {"researcher", "critic"}, member_ids
                    if mode == "debate":
                        assert member_ids[0] == "researcher", member_ids
                        assert member_ids[-1] == "synthesizer", member_ids
                    assert_timeline(base, queued["run_id"])
                    assert_secret_hygiene(output)

                pinned = crew_workflow(
                    "phase18-pinned",
                    "sequential",
                    "phase18-standard",
                    "phase18-abliterated",
                )
                pinned["nodes"][1]["pin_enabled"] = True
                pinned["nodes"][1]["pinned_output"] = {
                    "kind": "crew",
                    "mode": "sequential",
                    "transcript": [
                        {
                            "turn": 1,
                            "member_id": "researcher",
                            "name": "Researcher",
                            "role": "Researcher",
                            "provider_id": "phase18-standard",
                            "from": "input",
                            "to": "critic",
                            "content": "pinned brief",
                            "status": "ok",
                        }
                    ],
                    "final_output": "pinned brief",
                    "members_ran": ["researcher"],
                    "handoffs": 1,
                }
                call(
                    base,
                    scoped("/api/workflows"),
                    method="POST",
                    status=201,
                    payload={"workflow": pinned, "expected_revision": None},
                )
                queued = call(
                    base,
                    "/api/runs",
                    method="POST",
                    status=202,
                    payload={"workflow_id": "phase18-pinned", "input": {"prompt": "pin me"}},
                )
                finished = wait_run(base, queued["run_id"])
                assert finished["state"] == "succeeded", finished
                pinned_output = crew_output(finished)
                assert pinned_output["final_output"] == "pinned brief", pinned_output
                assert_timeline(base, queued["run_id"])

                portuguese = call(
                    base,
                    "/api/workflows/generate",
                    method="POST",
                    payload={
                        "workspace_id": WORKSPACE,
                        "prompt": "Monte uma equipe de agentes com debate e crítico red team",
                        "mode": "replace",
                    },
                )
                assert portuguese["source"] == "planner", portuguese
                graph = portuguese["workflow"]
                assert graph["schema_version"] == 16, graph
                crew = next(node for node in graph["nodes"] if node["kind"] == "crew")
                assert crew["crew"]["mode"] == "debate", crew
                bound = {member["provider_id"] for member in crew["crew"]["members"]}
                assert "phase18-standard" in bound, bound
                assert "phase18-abliterated" in bound, bound
                assert_secret_hygiene(portuguese)

                english = call(
                    base,
                    "/api/workflows/generate",
                    method="POST",
                    payload={
                        "workspace_id": WORKSPACE,
                        "prompt": "Build a crew debate with a red team critic",
                        "mode": "replace",
                    },
                )
                english_graph = english["workflow"]
                assert english_graph["schema_version"] == 16, english_graph
                assert any(node["kind"] == "crew" for node in english_graph["nodes"]), english_graph
                assert_secret_hygiene(english)

                templates = call(base, "/api/workflow-templates")
                assert any(item["id"] == "multi-agent-research-critique-crew" for item in templates)
                instantiated = call(
                    base,
                    scoped("/api/workflow-templates/multi-agent-research-critique-crew/instantiate"),
                    method="POST",
                    status=201,
                    payload={},
                )
                created = instantiated["workflow"]["workflow"]
                assert created["schema_version"] == 16, created
                crew = next(node for node in created["nodes"] if node["kind"] == "crew")
                roles = [member["role"] for member in crew["crew"]["members"]]
                assert roles == ["Researcher", "Critic", "Synthesizer"], roles
                bound = {member["provider_id"] for member in crew["crew"]["members"]}
                assert "phase18-standard" in bound, bound
                assert "phase18-abliterated" in bound, bound
                assert_secret_hygiene(instantiated)
    finally:
        mock.shutdown()
    print(json.dumps({"studio_phase18_api": "passed"}))


if __name__ == "__main__":
    main()
