"""Profile route resolution uses real selection, without contacting a model."""
import os
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_agent_api_smoke import call


class NoCalls(BaseHTTPRequestHandler):
    calls = 0

    def do_POST(self):
        type(self).calls += 1
        self.send_error(500)

    def do_GET(self):
        type(self).calls += 1
        self.send_error(500)

    def log_message(self, *_):
        pass


def provider(base, url, id, *, enabled=True, env=None):
    draft = {"id": id, "name": id, "kind": "openai_compatible",
             "classification": "abliterated", "locality": "local",
             "model_id": "stand-in", "base_url": url, "enabled": enabled}
    if env:
        draft["api_key_env"] = env
    call(base, "/api/model-providers", method="POST", status=201, payload=draft)


def profile(base, id, primary, *, enabled=True, fallback=None):
    draft = {"id": id, "name": id, "harness": "openai_compatible",
             "provider_id": primary, "permission_mode": "manual", "enabled": enabled}
    if fallback:
        draft["fallback_provider_id"] = fallback
    call(base, "/api/agent-profiles", method="POST", status=201, payload=draft)


def resolve(base, id):
    result = call(base, f"/api/agent-profiles/{id}/resolve", method="POST", payload={})
    assert result["id"] == id, result
    check = result["resolution"]
    assert check["check_scope"] == "profile_defaults_configuration_only", check
    assert check["remote_verified"] is False, check
    return check


def main():
    mock = ThreadingHTTPServer(("127.0.0.1", 0), NoCalls)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    url = f"http://127.0.0.1:{mock.server_address[1]}/v1"
    os.environ.pop("REDDINGTON_P99_TEST_ABSENT", None)
    try:
        with TemporaryDirectory() as tmp, launch(test_binary(), Path(tmp) / "p99.sqlite") as base:
            provider(base, url, "p99-model")
            provider(base, url, "p99-disabled-model", enabled=False)
            provider(base, url, "p99-needs-env", env="REDDINGTON_P99_TEST_ABSENT")
            profile(base, "p99-ready", "p99-model", fallback="llama-local")
            profile(base, "p99-off", "p99-model", enabled=False)
            profile(base, "p99-fallback", "p99-disabled-model", fallback="p99-model")
            profile(base, "p99-secret", "p99-needs-env")
            configured = resolve(base, "p99-ready")
            assert configured["state"] == "resolved", configured
            assert configured["primary"] == {"provider_id": "p99-model", "configured": True, "issues": []}, configured
            assert configured["fallback"]["provider_id"] == "llama-local", configured
            route = configured["route"]
            assert route["provider_id"] == "p99-model" and route["classification"] == "abliterated", route
            assert route["locality"] == "local" and route["permission_mode"] == "manual" and route["dry_run"], route
            assert resolve(base, "p99-fallback")["route"]["provider_id"] == "p99-model"
            missing = resolve(base, "p99-secret")
            assert not missing["primary"]["configured"] and "referenced secret is not configured" in missing["primary"]["issues"], missing
            disabled = resolve(base, "p99-off")
            assert disabled["state"] == "unresolved" and disabled["route"] is None, disabled
            assert "disabled" in disabled["reason"], disabled
            assert "resolution" not in call(base, "/api/agent-profiles/p99-ready")
            call(base, "/api/agent-profiles/p99-absent/resolve", method="POST", status=404, payload={})

            graph = {"schema_version": 26, "id": "p99-flow", "name": "Profile route",
                     "nodes": [
                         {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                         {"id": "agent", "kind": "agent", "agent": {"profile_id": "p99-ready", "prompt": "Preview"}},
                     ], "edges": [{"from": "start", "from_port": "main", "to": "agent", "to_port": "main"}]}
            saved = call(base, "/api/workflows", method="POST", status=201,
                         payload={"workflow": graph, "expected_revision": None})
            planned = call(base, "/api/workflows/p99-flow/agent-nodes/agent/plan", method="POST",
                           payload={"revision": saved["revision"]})
            assert planned == route, (planned, route)
            agents = call(base, "/api/navigator")["agents"]
            assert next(agent for agent in agents if agent["id"] == "p99-ready")["profile"] is True
            assert next(agent for agent in agents if agent["id"] == "local")["profile"] is False
            assert NoCalls.calls == 0
    finally:
        mock.shutdown()
    print("phase 99 profile routing configuration smoke passed")


if __name__ == "__main__":
    main()
