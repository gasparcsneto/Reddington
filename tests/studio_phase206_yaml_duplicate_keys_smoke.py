"""Refuse ambiguous YAML specs before saving; run the valid imported action."""
import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, step

SPEC = """openapi: 3.0.0
info:
  title: Phase 206
  version: "1.0"
servers:
  - url: {base}
paths:
  /items:
    get:
      operationId: listItems
      description: |
        path: first
        path: second
"""


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        self.server.seen.append(self.path)
        body = b'{"items":["phase206-item"]}'
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def main():
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    mock.seen = []
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    try:
        spec = SPEC.format(base=f"http://127.0.0.1:{mock.server_address[1]}")
        with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "p206.sqlite") as base:
            path = "/api/integrations/import-spec"
            before = call(base, "/api/integrations/packages")["packages"]
            for bad in [
                spec + "info: overwritten\n",
                spec.replace("    get:", "    get: ignored\n    get:"),
                spec.replace("  version:", '  "title": duplicate\n  version:'),
                spec.replace("paths:", "    url: https://example.invalid\npaths:"),
                spec + "private-label: one\nprivate-label: two\n",
            ]:
                for save in (False, True):
                    refused = call(base, path, method="POST", status=400,
                                   payload={"spec": bad, "save": save})
                    assert "duplicate mapping key" in refused["message"], refused
                    assert "private-label" not in refused["message"], refused
            assert call(base, "/api/integrations/packages")["packages"] == before
            assert not mock.seen
            accepted = call(base, path, method="POST", status=201, payload={"spec": spec})
            operation = accepted["operations"][0]
            assert operation["summary"] == "path: first\npath: second", operation
            node = {"id": "list", **operation["node"]}
            node["http"]["allow_private_hosts"] = True
            call(base, "/api/workflows", method="POST", status=201,
                 payload={"workflow": chain("p206-yaml", [node]), "expected_revision": None})
            run = run_to_end(base, "p206-yaml", {})
            assert run["state"] == "succeeded", run
            assert "phase206-item" in json.dumps(step(run, "list")["output"])
            thread = call(base, "/api/chat/sessions", method="POST", status=201,
                          payload={"mode": "workflow", "workflow_id": "p206-yaml", "title": "Imported action"})
            turn = call(base, f"/api/chat/sessions/{thread['id']}/messages",
                        method="POST", payload={"content": "List items"})
            linked = call(base, f"/api/runs/{turn['assistant']['run_id']}")
            assert linked["state"] == "succeeded", linked
            assert "phase206-item" in json.dumps(step(linked, "list")["output"])
            assert mock.seen == ["/items", "/items"], mock.seen
    finally:
        mock.shutdown()
        mock.server_close()
    print("phase 206 duplicate YAML rejection and valid graph/chat action passed")


if __name__ == "__main__":
    main()
