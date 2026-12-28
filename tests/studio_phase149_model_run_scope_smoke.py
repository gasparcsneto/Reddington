"""Router and crew prompts use only the executing run, including linked chat."""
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
        with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "phase149.sqlite") as base:
            provider(base, f"http://127.0.0.1:{mock.server_address[1]}")
            flow = chain("p149-model", [
                {"id": "router", "kind": "router", "router": {
                    "strategy": "fallback_chain", "provider_chain": ["p53-model"],
                    "prompt": "Router {{trigger.prompt}} / {{later.marker}}",
                }},
                {"id": "crew", "kind": "crew", "crew": {
                    "mode": "sequential", "task_prompt": "Crew {{trigger.prompt}} / {{later.marker}}",
                    "members": [
                        {"id": "one", "name": "One", "role": "review", "provider_id": "p53-model",
                         "system_prompt": "Review."},
                        {"id": "two", "name": "Two", "role": "lead", "provider_id": "p53-model",
                         "system_prompt": "Finish."},
                    ],
                }},
                {"id": "later", "kind": "set", "fields": {"marker": "from-previous-run"}},
            ], schema=32)
            save(base, flow)
            for prompt in ("scope-first", "scope-second"):
                assert run_to_end(base, "p149-model", {"prompt": prompt})["state"] == "succeeded"
            thread = call(base, "/api/chat/sessions", method="POST", status=201,
                          payload={"mode": "workflow", "workflow_id": "p149-model"})
            turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                        payload={"content": "scope-third"})
            assert call(base, f"/api/runs/{turn['assistant']['run_id']}")["state"] == "succeeded"
            assert len(PROMPTS) == 9, PROMPTS
            for prompt in ("scope-first", "scope-second", "scope-third"):
                matching = [p for p in PROMPTS if prompt in p]
                assert len(matching) == 3, matching
                assert sum(f"Router {prompt} / {{{{later.marker}}}}" in p for p in matching) == 1
                assert sum(f"Crew {prompt} / {{{{later.marker}}}}" in p for p in matching) == 2
                assert all("from-previous-run" not in p for p in matching), matching
    finally:
        mock.shutdown()
        mock.server_close()
    print(json.dumps({"studio_phase149_model_run_scope": "passed"}))


if __name__ == "__main__":
    main()
