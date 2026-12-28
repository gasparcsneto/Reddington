"""LLM prompt paths remain literal and configured expressions stay run-local."""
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
        with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "phase158.sqlite") as base:
            provider(base, f"http://127.0.0.1:{mock.server_address[1]}")
            flow = chain("p158-model", [
                {"id": "prior", "kind": "set", "fields": {"private_marker": "must-not-expand"}},
                {"id": "ask", "kind": "llm", "model": {
                    "provider_id": "p53-model",
                    "prompt": "Configured {{start.prompt}} / {{later.marker}}",
                    "prompt_path": ["prompt"],
                }},
                {"id": "later", "kind": "set", "fields": {"marker": "previous-run-only"}},
            ], schema=32)
            save(base, flow)
            literal = "{{input.private_marker}}"
            for tag in ("scope-first", "scope-second"):
                assert run_to_end(base, "p158-model", {"prompt": f"{tag} {literal}"})["state"] == "succeeded"
            thread = call(base, "/api/chat/sessions", method="POST", status=201,
                          payload={"mode": "workflow", "workflow_id": "p158-model"})
            turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                        payload={"content": "scope-third " + literal})
            assert call(base, f"/api/runs/{turn['assistant']['run_id']}")["state"] == "succeeded"
            assert len(PROMPTS) == 3, PROMPTS
            for tag, prompt in zip(("scope-first", "scope-second", "scope-third"), PROMPTS):
                assert f"Configured {tag} {literal} / {{{{later.marker}}}}" in prompt, prompt
                assert f"\n\n{tag} {literal}" in prompt, prompt
                assert "previous-run-only" not in prompt and "must-not-expand" not in prompt, prompt
    finally:
        mock.shutdown()
        mock.server_close()
    print(json.dumps({"studio_phase158_llm_run_scope": "passed"}))


if __name__ == "__main__":
    main()
