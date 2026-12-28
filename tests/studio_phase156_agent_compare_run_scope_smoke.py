"""Agent and comparison prompts keep received text literal and run-local."""
import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase53_session_sandbox_smoke import provider
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save

PROMPTS = []


class Stub(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        user = next(message["content"] for message in request["messages"] if message["role"] == "user")
        PROMPTS.append(user if isinstance(user, str) else json.dumps(user))
        raw = json.dumps({"choices": [{"message": {"role": "assistant", "content": "Reviewed"}}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)


def main():
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Stub)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    try:
        with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "phase156.sqlite") as base:
            provider(base, f"http://127.0.0.1:{mock.server_address[1]}")
            call(base, "/api/agent-profiles", method="POST", status=201, payload={
                "id": "scope-profile", "name": "Scope profile", "harness": "local_agent",
                "provider_id": "p53-model", "permission_mode": "full_access",
                "system_instructions": "Profile {{trigger.prompt}}",
            })
            flow = chain("p156-model", [
                {"id": "prior", "kind": "set", "fields": {"private_marker": "should-not-expand"}},
                {"id": "agent", "kind": "agent", "agent": {
                    "provider_id": "p53-model", "harness": "openai_compatible",
                    "prompt": "Agent {{trigger.prompt}} / {{later.marker}}",
                }},
                {"id": "compare", "kind": "compare", "compare": {
                    "prompt": "Compare {{trigger.prompt}} / {{later.marker}}",
                    "prompt_path": ["prompt"], "strategy": "fastest",
                    "candidates": [
                        {"id": "plain", "provider_id": "p53-model"},
                        {"id": "profile", "agent_id": "scope-profile", "provider_id": "p53-model"},
                    ],
                }},
                {"id": "later", "kind": "set", "fields": {"marker": "previous-run-only"}},
            ], schema=32)
            save(base, flow)
            literal = "{{input.private_marker}}"
            for tag in ("scope-first", "scope-second"):
                assert run_to_end(base, "p156-model", {"prompt": f"{tag} {literal}"})["state"] == "succeeded"
            thread = call(base, "/api/chat/sessions", method="POST", status=201,
                          payload={"mode": "workflow", "workflow_id": "p156-model"})
            turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                        payload={"content": "scope-third " + literal})
            assert call(base, f"/api/runs/{turn['assistant']['run_id']}")["state"] == "succeeded"
            assert len(PROMPTS) == 9, PROMPTS
            for tag in ("scope-first", "scope-second", "scope-third"):
                matching = [p for p in PROMPTS if tag in p]
                assert len(matching) == 3, matching
                assert sum(f"Agent {tag} {literal} / {{{{later.marker}}}}" in p for p in matching) == 1
                assert sum(f"Compare {tag} {literal} / {{{{later.marker}}}}" in p for p in matching) == 2
                assert sum(f"Profile {tag} {literal}" in p for p in matching) == 1
                assert all("previous-run-only" not in p and "should-not-expand" not in p
                           for p in matching), matching
    finally:
        mock.shutdown()
        mock.server_close()
    print(json.dumps({"studio_phase156_agent_compare_run_scope": "passed"}))


if __name__ == "__main__":
    main()
