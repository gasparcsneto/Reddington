"""Exercise the visual multi-model Arena and workflow regression tests."""

import json
import os
import sqlite3
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, max_schema, test_binary

WORKSPACE = "phase33-lab"


def scoped(path, workspace_id=WORKSPACE):
    join = "&" if "?" in path else "?"
    return f"{path}{join}workspace_id={workspace_id}"


def call(base, path, *, method="GET", payload=None, status=200, timeout=30):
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
        content_type = response.headers.get_content_type()
        if not raw or content_type != "application/json":
            return raw
        return json.loads(raw)


def publish(base, workflow, status=201):
    return call(
        base,
        scoped("/api/workflows"),
        method="POST",
        payload={"workflow": workflow, "expected_revision": None},
        status=status,
    )


def transform_workflow():
    return {
        "schema_version": 26,
        "id": "phase33-qa",
        "name": "Phase 33 QA workflow",
        "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {
                "id": "shape",
                "kind": "transform",
                "transform": {
                    "operation": "template",
                    "template": "workflow:{{input.prompt}}",
                    "output_field": "transformed",
                },
            },
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "shape", "to_port": "main"}],
    }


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
            text = f"abliterated:{prompt[-48:]}"
        elif "cloud" in model:
            text = f"cloud:{prompt[-48:]}"
        else:
            text = f"standard:{prompt[-48:]}"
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


def register_provider(base, provider_id, name, classification, locality, model_id, base_url):
    payload = {
        "id": provider_id,
        "name": name,
        "kind": "openai_compatible",
        "classification": classification,
        "locality": locality,
        "model_id": model_id,
        "enabled": True,
    }
    if locality == "cloud":
        payload["base_url"] = "https://example.invalid/v1"
        payload["api_key_env"] = "PHASE33_CLOUD_KEY"
    else:
        payload["base_url"] = f"{base_url}/v1"
    return call(
        base,
        "/api/model-providers",
        method="POST",
        status=201,
        payload=payload,
    )


def main():
    binary = test_binary()
    mock, mock_base = start_mock()
    os.environ["PHASE33_CLOUD_KEY"] = "phase33-cloud-placeholder"
    try:
        with TemporaryDirectory() as directory:
            db = Path(directory) / "phase33.sqlite"
            with launch(binary, db) as base:
                call(
                    base,
                    "/api/workspaces",
                    method="POST",
                    status=201,
                    payload={"id": WORKSPACE, "name": "Phase 33 Lab"},
                )
                register_provider(
                    base, "phase33-standard", "Phase 33 Standard", "standard", "local", "studio-standard", mock_base
                )
                register_provider(
                    base,
                    "phase33-abliterated",
                    "Phase 33 Abliterated",
                    "abliterated",
                    "local",
                    "studio-abliterated",
                    mock_base,
                )
                register_provider(
                    base, "phase33-cloud", "Phase 33 Cloud", "standard", "cloud", "studio-cloud", mock_base
                )

                call(
                    base,
                    scoped("/api/arena/run"),
                    method="POST",
                    status=400,
                    payload={
                        "prompt": "need two candidates",
                        "candidates": [{"provider_id": "phase33-standard"}],
                    },
                )
                arena = call(
                    base,
                    scoped("/api/arena/run"),
                    method="POST",
                    status=201,
                    payload={
                        "prompt": "arena prompt",
                        "system_prompt": "compare fairly",
                        "candidates": [
                            {"provider_id": "phase33-standard"},
                            {"provider_id": "phase33-abliterated"},
                            {"provider_id": "phase33-cloud", "model_id": "studio-cloud"},
                        ],
                    },
                    timeout=40,
                )
                assert arena["workspace_id"] == WORKSPACE, arena
                assert len(arena["candidates"]) == 3, arena
                assert len(arena["results"]) == 3, arena
                tiers = {item["model_tier"] for item in arena["candidates"]}
                locations = {item["location"] for item in arena["candidates"]}
                assert "standard" in tiers and "abliterated" in tiers, arena
                assert "local" in locations and "cloud" in locations, arena
                by_provider = {item["provider_id"]: item for item in arena["results"]}
                assert by_provider["phase33-standard"]["status"] == "ok", arena
                assert by_provider["phase33-abliterated"]["status"] == "ok", arena
                assert by_provider["phase33-standard"]["output"].startswith("standard:"), arena
                assert by_provider["phase33-abliterated"]["output"].startswith("abliterated:"), arena
                assert by_provider["phase33-cloud"]["status"] in {"ok", "error"}, arena
                for result in arena["results"]:
                    assert result["latency_ms"] >= 0, result
                    assert result["tokens_in"] >= 1, result
                    if result["status"] == "ok":
                        assert result["tokens_out"] >= 1, result
                    if result["provider_id"] != "phase33-cloud":
                        assert result["cost_usd"] == 0.0, result
                encoded = json.dumps(arena)
                assert "sk-" not in encoded, encoded
                assert "api_key" not in encoded, encoded

                voted = call(
                    base,
                    scoped(f"/api/arena/runs/{arena['id']}/vote"),
                    method="POST",
                    payload={"winner_index": 1, "notes": "abliterated reply was clearer"},
                )
                assert voted["winner_index"] == 1, voted
                assert voted["notes"] == "abliterated reply was clearer", voted

                history = call(base, scoped("/api/arena/runs?limit=10"))
                assert history and history[0]["id"] == arena["id"], history
                listed = call(base, scoped("/api/arena/runs"))
                assert any(item["id"] == arena["id"] for item in listed), listed

                call(base, scoped(f"/api/arena/runs/{arena['id']}"), method="DELETE", status=204)
                remaining = call(base, scoped("/api/arena/runs"))
                assert all(item["id"] != arena["id"] for item in remaining), remaining
                call(base, scoped(f"/api/arena/runs/{arena['id']}"), status=404)

                publish(base, transform_workflow())
                listed_tests = call(base, scoped("/api/workflows/phase33-qa/tests"))
                assert listed_tests["tests"] == [], listed_tests

                passing = call(
                    base,
                    scoped("/api/workflows/phase33-qa/tests"),
                    method="POST",
                    status=201,
                    payload={
                        "id": "phase33-pass",
                        "name": "Happy path",
                        "description": "Transform writes the prompt",
                        "input_payload": {"prompt": "hello"},
                        "assertions": [
                            {"type": "status_ok"},
                            {"type": "contains", "value": "workflow:hello"},
                            {"type": "not_contains", "value": "secret-token"},
                            {"type": "equals_path", "target": "shape.transformed", "value": "workflow:hello"},
                            {"type": "max_latency_ms", "value": 20000},
                        ],
                    },
                )
                assert passing["id"] == "phase33-pass", passing
                failing = call(
                    base,
                    scoped("/api/workflows/phase33-qa/tests"),
                    method="POST",
                    status=201,
                    payload={
                        "name": "Intentional fail",
                        "input_payload_json": {"prompt": "hello"},
                        "assertions": [
                            {"type": "status_ok"},
                            {"type": "contains", "value": "missing-needle"},
                            {"type": "not_contains", "value": "workflow:hello"},
                            {"type": "equals_path", "target": "shape.transformed", "value": "nope"},
                            {"type": "max_latency_ms", "value": 20000},
                        ],
                    },
                )
                patched = call(
                    base,
                    scoped(f"/api/workflows/phase33-qa/tests/{failing['id']}"),
                    method="PATCH",
                    payload={"description": "expected to fail"},
                )
                assert patched["description"] == "expected to fail", patched

                report = call(
                    base,
                    scoped("/api/workflows/phase33-qa/tests/run"),
                    method="POST",
                    payload={},
                    timeout=40,
                )
                assert report["total"] == 2, report
                assert report["passed"] == 1, report
                assert report["failed"] == 1, report
                by_id = {item["test_id"]: item for item in report["results"]}
                assert by_id["phase33-pass"]["passed"] is True, report
                assert by_id[failing["id"]]["passed"] is False, report
                fail_types = {item["type"]: item["passed"] for item in by_id[failing["id"]]["assertions"]}
                assert fail_types["status_ok"] is True, fail_types
                assert fail_types["contains"] is False, fail_types
                assert fail_types["not_contains"] is False, fail_types
                assert fail_types["equals_path"] is False, fail_types
                assert fail_types["max_latency_ms"] is True, fail_types
                assert by_id["phase33-pass"]["run_id"], report

                latest = call(base, scoped("/api/workflows/phase33-qa/tests"))
                assert latest["latest_run"]["id"] == report["id"], latest
                history_runs = call(base, scoped("/api/workflows/phase33-qa/test-runs"))
                assert history_runs["runs"][0]["id"] == report["id"], history_runs
                exported = call(base, scoped("/api/workflows/phase33-qa/test-runs?format=json"))
                assert exported["runs"][0]["failed"] == 1, exported

                selected = call(
                    base,
                    scoped("/api/workflows/phase33-qa/tests/run"),
                    method="POST",
                    payload={"test_ids": ["phase33-pass"]},
                    timeout=40,
                )
                assert selected["total"] == 1 and selected["passed"] == 1, selected

                call(
                    base,
                    scoped(f"/api/workflows/phase33-qa/tests/{failing['id']}"),
                    method="DELETE",
                    status=204,
                )
                remaining_tests = call(base, scoped("/api/workflows/phase33-qa/tests"))
                assert all(item["id"] != failing["id"] for item in remaining_tests["tests"]), remaining_tests

                health = call(base, "/api/system/health")
                assert health["schema_version"] == max_schema(), health
                assert health["studio_phase"] == 35, health

                version = sqlite3.connect(db).execute("PRAGMA user_version").fetchone()[0]
                assert version == 70, version
                tables = {
                    row[0]
                    for row in sqlite3.connect(db).execute(
                        "SELECT name FROM sqlite_master WHERE type='table'"
                    )
                }
                assert {"arena_runs", "workflow_tests", "workflow_test_runs"} <= tables, tables
    finally:
        mock.shutdown()
        os.environ.pop("PHASE33_CLOUD_KEY", None)

    print(json.dumps({"studio_phase33_api": "passed"}))


if __name__ == "__main__":
    main()
