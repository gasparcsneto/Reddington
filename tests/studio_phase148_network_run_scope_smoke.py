"""HTTP and inline web extraction cannot read another run's node output."""
import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import parse_qs, urlsplit

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step

REQUESTS = []


class Stub(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        REQUESTS.append((parse_qs(urlsplit(self.path).query), self.headers["X-Scope"], body))
        response = b'{"done":true}'
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(response)))
        self.end_headers()
        self.wfile.write(response)


def verify(run, prompt):
    assert run["state"] == "succeeded", run
    text = step(run, "extract")["output"]["text"]
    assert prompt in text and "from-previous-run" not in text, text


def main():
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Stub)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    try:
        with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "phase148.sqlite") as base:
            flow = chain("p148-network", [
                {"id": "http", "kind": "http", "http": {
                    "method": "POST", "url": f"http://127.0.0.1:{mock.server_address[1]}/probe",
                    "allow_private_hosts": True, "query_params": {"future": "{{later.marker}}"},
                    "headers": {"X-Scope": "{{later.marker}}"},
                    "body_json": {"later": "{{later.marker}}", "prompt": "{{trigger.prompt}}"},
                }},
                {"id": "extract", "kind": "web_extract", "web_extract": {
                    "html_input": "<p>{{trigger.prompt}} / {{later.marker}}</p>", "mode": "text",
                }},
                {"id": "later", "kind": "set", "fields": {"marker": "from-previous-run"}},
            ], schema=25)
            save(base, flow)
            for prompt in ("scope-first", "scope-second"):
                verify(run_to_end(base, "p148-network", {"prompt": prompt}), prompt)
            thread = call(base, "/api/chat/sessions", method="POST", status=201,
                          payload={"mode": "workflow", "workflow_id": "p148-network"})
            turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                        payload={"content": "scope-third"})
            verify(call(base, f"/api/runs/{turn['assistant']['run_id']}"), "scope-third")
            assert len(REQUESTS) == 3, REQUESTS
            for capture, prompt in zip(REQUESTS, ("scope-first", "scope-second", "scope-third")):
                query, header, body = capture
                assert query == {"future": ["{{later.marker}}"]}, capture
                assert header == "{{later.marker}}" and body == {
                    "later": "{{later.marker}}", "prompt": prompt,
                }, capture
    finally:
        mock.shutdown()
        mock.server_close()
    print(json.dumps({"studio_phase148_network_run_scope": "passed"}))


if __name__ == "__main__":
    main()
