"""Exercise model discovery, one-click import, secret hygiene, and analytics."""

import json
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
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
    for _ in range(160):
        view = call(base, f"/api/runs/{run_id}")
        if view["state"] in {"succeeded", "dead_letter", "cancelled"}:
            return view
        time.sleep(0.05)
    raise AssertionError(f"run {run_id} did not finish")


class MockHandler(BaseHTTPRequestHandler):
    routes = {}

    def log_message(self, format, *args):
        return

    def do_GET(self):
        payload = self.routes.get(self.path)
        if payload is None:
            self.send_response(404)
            self.end_headers()
            return
        encoded = json.dumps(payload).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(encoded)))
        self.end_headers()
        self.wfile.write(encoded)


def start_mock(routes):
    handler = type("Handler", (MockHandler,), {"routes": routes})
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    host, port = server.server_address
    return server, f"http://{host}:{port}"


def arena_workflow(workflow_id):
    return {
        "schema_version": 13,
        "id": workflow_id,
        "name": "Phase 11 arena",
        "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "manual"},
            {
                "id": "arena",
                "kind": "compare",
                "compare": {
                    "prompt": "Answer briefly.",
                    "strategy": "manual_pick",
                    "candidates": [
                        {
                            "id": "standard",
                            "agent_id": "local-writer",
                            "routing_classification": "standard",
                        },
                        {
                            "id": "abliterated",
                            "agent_id": "local-reviewer",
                            "routing_classification": "abliterated",
                        },
                    ],
                },
            },
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "arena", "to_port": "main"}],
    }


def main():
    ollama, ollama_base = start_mock(
        {
            "/api/tags": {
                "models": [
                    {"name": "llama3.2:latest"},
                    {"name": "dolphin-llama:latest"},
                ]
            }
        }
    )
    openai, openai_base = start_mock(
        {
            "/v1/models": {
                "data": [
                    {"id": "studio-standard"},
                    {"id": "studio-abliterated-preview"},
                    {"id": "uncensored-helper"},
                ]
            }
        }
    )
    llama, llama_base = start_mock(
        {
            "/props": {"model_path": "/models/qwen2.5-7b-instruct.gguf"},
            "/v1/models": {"data": [{"id": "qwen2.5-7b-instruct"}]},
        }
    )
    binary = test_binary()
    try:
        with TemporaryDirectory() as directory:
            with launch(binary, Path(directory) / "phase11.sqlite") as base:
                call(
                    base,
                    "/api/providers/discover",
                    method="POST",
                    status=422,
                    payload={"base_url": openai_base, "api_key": "sk-secret"},
                )
                call(
                    base,
                    "/api/providers/discover",
                    method="POST",
                    status=400,
                    payload={"base_url": openai_base, "api_key_env": "sk-secret"},
                )

                ollama_found = call(
                    base,
                    "/api/providers/discover",
                    method="POST",
                    payload={"base_url": ollama_base, "scan_local": False, "timeout_ms": 1500},
                )
                ollama_models = {
                    item["model_id"]: item
                    for endpoint in ollama_found["endpoints"]
                    for item in endpoint["models"]
                }
                assert "llama3.2:latest" in ollama_models, ollama_found
                assert ollama_models["llama3.2:latest"]["classification"] == "standard"
                assert ollama_models["dolphin-llama:latest"]["classification"] == "abliterated"
                assert ollama_found["endpoints"][0]["runtime"] == "ollama"
                assert ollama_found["endpoints"][0]["locality"] == "local"

                openai_found = call(
                    base,
                    "/api/providers/discover",
                    method="POST",
                    payload={"base_url": f"{openai_base}/v1", "timeout_ms": 1500},
                )
                openai_models = {
                    item["model_id"]: item
                    for endpoint in openai_found["endpoints"]
                    for item in endpoint["models"]
                }
                assert openai_models["studio-standard"]["classification"] == "standard"
                assert openai_models["studio-abliterated-preview"]["classification"] == "abliterated"
                assert openai_models["uncensored-helper"]["classification"] == "abliterated"
                assert openai_found["endpoints"][0]["runtime"] == "openai_compat"

                llama_found = call(
                    base,
                    "/api/providers/discover",
                    method="POST",
                    payload={"base_url": llama_base, "timeout_ms": 1500},
                )
                assert llama_found["endpoints"][0]["runtime"] == "llama.cpp", llama_found
                llama_ids = {
                    item["model_id"]
                    for endpoint in llama_found["endpoints"]
                    for item in endpoint["models"]
                }
                assert "qwen2.5-7b-instruct" in llama_ids or "qwen2.5-7b-instruct.gguf" in llama_ids

                imported = call(
                    base,
                    "/api/providers/discover/import",
                    method="POST",
                    status=(200, 201),
                    payload={
                        "base_url": f"{openai_base}/v1",
                        "models": [
                            {
                                "model_id": "studio-standard",
                                "classification": "standard",
                                "runtime": "openai_compat",
                                "locality": "local",
                            },
                            {
                                "model_id": "studio-abliterated-preview",
                                "classification": "abliterated",
                                "runtime": "openai_compat",
                                "locality": "local",
                            },
                        ],
                    },
                )
                assert len(imported["imported"]) == 2, imported
                encoded = json.dumps(imported)
                assert "sk-" not in encoded
                assert '"api_key"' not in encoded

                again = call(
                    base,
                    "/api/providers/discover/import",
                    method="POST",
                    status=(200, 201),
                    payload={
                        "base_url": f"{openai_base}/v1",
                        "models": [
                            {
                                "model_id": "studio-standard",
                                "classification": "standard",
                                "runtime": "openai_compat",
                                "locality": "local",
                            }
                        ],
                    },
                )
                assert again["imported"] == []
                assert again["skipped"][0]["reason"] == "already registered"

                listed = call(base, "/api/model-providers")
                ids = {item["model_id"] for item in listed}
                assert "studio-standard" in ids
                assert "studio-abliterated-preview" in ids

                call(
                    base,
                    "/api/workflows",
                    method="POST",
                    status=201,
                    payload={"workflow": arena_workflow("phase11-arena"), "expected_revision": None},
                )
                queued = call(
                    base,
                    "/api/runs",
                    method="POST",
                    status=202,
                    payload={"workflow_id": "phase11-arena", "input": {"prompt": "hello"}},
                )
                finished = wait_run(base, queued["run_id"])
                assert finished["state"] == "succeeded", finished
                picked = call(
                    base,
                    f"/api/runs/{queued['run_id']}/comparisons/arena/winner",
                    method="POST",
                    payload={"candidate_id": "abliterated"},
                )
                assert picked["winner_candidate_id"] == "abliterated"

                summary = call(base, "/api/analytics/summary")
                assert summary["total_runs"] >= 1, summary
                assert summary["succeeded"] >= 1, summary
                assert summary["success_rate"] > 0, summary
                assert summary["recent_runs"], summary
                assert any(item["kind"] == "compare" for item in summary["node_kinds"]), summary
                wins = sum(item.get("arena_wins", 0) for item in summary["providers"])
                assert wins >= 1 or any(
                    item.get("abliterated", 0) >= 1 for item in summary["providers"]
                ), summary
                encoded = json.dumps(summary)
                assert "sk-" not in encoded
                print(json.dumps({"studio_phase11_api": "passed"}))
    finally:
        ollama.shutdown()
        openai.shutdown()
        llama.shutdown()


if __name__ == "__main__":
    main()
