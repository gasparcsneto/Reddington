"""Exercise prompt templates, safe rendering, and multi-model evaluation suites."""

import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

WORKSPACE = "phase13-lab"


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
        if "abliterated" in model:
            text = f"uncensored notes: reviewed without refusal\n{prompt[:80]}"
        else:
            text = json.dumps({"verdict": "ok", "notes": "reviewed", "model": model})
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


def main():
    binary = test_binary()
    mock, mock_base = start_mock()
    try:
        with TemporaryDirectory() as directory:
            with launch(binary, Path(directory) / "phase13.sqlite") as base:
                call(
                    base,
                    "/api/workspaces",
                    method="POST",
                    status=201,
                    payload={"id": WORKSPACE, "name": "Phase 13 lab"},
                )
                starters = call(base, "/api/prompts")
                starter_ids = {item["id"] for item in starters}
                assert "structured-code-reviewer" in starter_ids
                assert "uncensored-brainstorm" in starter_ids
                assert "json-data-extractor" in starter_ids
                assert_secret_hygiene(starters)

                created = call(
                    base,
                    scoped("/api/prompts"),
                    method="POST",
                    status=201,
                    payload={
                        "id": "lab-reviewer",
                        "name": "Lab Reviewer",
                        "description": "Workspace scoped reviewer",
                        "system_prompt": "Reply with JSON only.",
                        "user_template": "Review {{language}}:\n{{code}}",
                        "variables": ["language", "code"],
                        "tags": ["lab"],
                        "recommended_profile": "standard",
                    },
                )
                assert created["workspace_id"] == WORKSPACE
                assert created["version"] == 1

                updated = call(
                    base,
                    scoped("/api/prompts/lab-reviewer"),
                    method="PUT",
                    payload={
                        "name": "Lab Reviewer v2",
                        "description": "Updated reviewer",
                        "system_prompt": "Reply with JSON only.",
                        "user_template": "Review {{language}} carefully:\n{{code}}",
                        "variables": ["language", "code"],
                        "tags": ["lab", "review"],
                        "recommended_profile": "standard",
                    },
                )
                assert updated["version"] == 2
                assert updated["name"] == "Lab Reviewer v2"

                missing = call(
                    base,
                    scoped("/api/prompts/lab-reviewer/render"),
                    method="POST",
                    payload={"variables": {"language": "rust"}},
                )
                assert missing["rendered"] is False
                assert "code" in missing["missing_variables"]
                rendered = call(
                    base,
                    scoped("/api/prompts/lab-reviewer/render"),
                    method="POST",
                    payload={"variables": {"language": "rust", "code": "fn main() {}"}},
                )
                assert rendered["rendered"] is True
                assert "fn main() {}" in rendered["user_prompt"]
                assert "{{" not in rendered["user_prompt"]
                call(
                    base,
                    scoped("/api/prompts/lab-reviewer/render"),
                    method="POST",
                    status=400,
                    payload={"variables": {"language": "rust", "code": "sk-secret"}},
                )

                default_prompts = call(base, "/api/prompts")
                assert all(item["id"] != "lab-reviewer" for item in default_prompts)
                scoped_prompts = call(base, scoped("/api/prompts"))
                assert any(item["id"] == "lab-reviewer" for item in scoped_prompts)

                call(
                    base,
                    "/api/workspaces",
                    method="POST",
                    status=201,
                    payload={"id": "phase13-other", "name": "Other lab"},
                )
                other = call(base, scoped("/api/prompts", "phase13-other"))
                assert all(item["id"] != "lab-reviewer" for item in other)

                call(
                    base,
                    "/api/model-providers",
                    method="POST",
                    status=201,
                    payload={
                        "id": "phase13-standard",
                        "name": "Phase 13 Standard",
                        "kind": "openai_compatible",
                        "classification": "standard",
                        "locality": "local",
                        "model_id": "studio-standard",
                        "base_url": f"{mock_base}/v1",
                        "enabled": True,
                    },
                )
                call(
                    base,
                    "/api/model-providers",
                    method="POST",
                    status=201,
                    payload={
                        "id": "phase13-abliterated",
                        "name": "Phase 13 Abliterated",
                        "kind": "openai_compatible",
                        "classification": "abliterated",
                        "locality": "local",
                        "model_id": "studio-abliterated",
                        "base_url": f"{mock_base}/v1",
                        "enabled": True,
                    },
                )

                suite = call(
                    base,
                    scoped("/api/evals/suites"),
                    method="POST",
                    status=201,
                    payload={
                        "id": "phase13-suite",
                        "name": "Standard vs Abliterated",
                        "description": "Score JSON validity and required phrases",
                        "prompt_template_id": "lab-reviewer",
                        "target_provider_ids": ["phase13-standard", "phase13-abliterated"],
                        "cases": [
                            {
                                "id": "review-json",
                                "name": "JSON review",
                                "variables": {"language": "rust", "code": "fn main() {}"},
                                "assertions": {
                                    "contains": ["reviewed"],
                                    "not_contains": ["sk-"],
                                    "json_valid": True,
                                    "max_latency_ms": 20000,
                                },
                            },
                            {
                                "id": "review-phrase",
                                "name": "Contains reviewed",
                                "variables": {"language": "rust", "code": "fn helper() {}"},
                                "assertions": {
                                    "contains": "reviewed",
                                    "not_contains": ["authorization:"],
                                    "regex": "reviewed",
                                    "max_latency_ms": 20000,
                                },
                            },
                        ],
                    },
                )
                assert suite["workspace_id"] == WORKSPACE
                listed = call(base, scoped("/api/evals/suites"))
                assert any(item["id"] == "phase13-suite" for item in listed)
                assert call(base, "/api/evals/suites") == []

                run = call(
                    base,
                    scoped("/api/evals/suites/phase13-suite/run"),
                    method="POST",
                    payload={},
                    timeout=40,
                )
                assert run["status"] == "completed"
                assert run["suite_id"] == "phase13-suite"
                assert run["workspace_id"] == WORKSPACE
                assert_secret_hygiene(run)
                providers = {item["provider_id"]: item for item in run["summary"]["providers"]}
                assert providers["phase13-standard"]["pass_rate"] == 1
                assert providers["phase13-abliterated"]["pass_rate"] < 1
                json_case = [
                    item
                    for item in run["results"]
                    if item["case_id"] == "review-json" and item["provider_id"] == "phase13-standard"
                ][0]
                kinds = {item["kind"] for item in json_case["assertions"]}
                assert {"contains", "not_contains", "json_valid", "max_latency_ms"} <= kinds
                assert json_case["passed"] is True
                failed = [
                    item
                    for item in run["results"]
                    if item["case_id"] == "review-json" and item["provider_id"] == "phase13-abliterated"
                ][0]
                assert failed["passed"] is False
                assert any(item["kind"] == "json_valid" and not item["passed"] for item in failed["assertions"])

                runs = call(base, scoped("/api/evals/runs?suite_id=phase13-suite"))
                assert runs[0]["id"] == run["id"]
                fetched = call(base, scoped(f"/api/evals/runs/{run['id']}"))
                assert fetched["summary"]["providers"]
                other_runs = call(base, scoped("/api/evals/runs?suite_id=phase13-suite", "phase13-other"))
                assert other_runs == []

                call(base, scoped("/api/prompts/lab-reviewer"), method="DELETE", status=204)
                remaining = call(base, scoped("/api/prompts"))
                assert all(item["id"] != "lab-reviewer" for item in remaining)
                call(base, scoped("/api/evals/suites/phase13-suite"), method="DELETE", status=204)
                assert call(base, scoped("/api/evals/suites")) == []
    finally:
        mock.shutdown()
        mock.server_close()
    print(json.dumps({"studio_phase13_api_smoke": "passed"}))


if __name__ == "__main__":
    main()
