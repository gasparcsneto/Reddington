"""Reject duplicate raw JSON spec keys before import, including downloads."""
import json
import os
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, step


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        self.server.seen.append(self.path)
        body = {
            "/duplicate": self.server.duplicate,
            "/valid": self.server.valid,
            "/items": '{"items":["phase210-item"]}',
        }[self.path].encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def raw_refusal(base, text):
    request = Request(base + "/api/integrations/import-spec", text.encode(),
                      {"Content-Type": "application/json"}, method="POST")
    try:
        with urlopen(request, timeout=20) as response:
            raise AssertionError(("unexpected success", response.status))
    except HTTPError as error:
        assert error.code == 400, error.code
        body = json.loads(error.read())
        assert "duplicate JSON object key" in body["message"], body
        assert "private-label" not in body["message"], body


def main():
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    mock.seen = []
    origin = f"http://127.0.0.1:{mock.server_address[1]}"
    spec = {"openapi": "3.0.0", "info": {"title": "Phase 210", "version": "1"},
            "servers": [{"url": origin}],
            "paths": {"/items": {"get": {"operationId": "listItems"}}}}
    mock.valid = json.dumps(spec)
    mock.duplicate = mock.valid[:-1] + ', "private-label": 1, "private-label": 2}'
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    previous = os.environ.get("REDDINGTON_ALLOW_LOCAL_WEB_EXTRACT")
    os.environ["REDDINGTON_ALLOW_LOCAL_WEB_EXTRACT"] = "1"
    try:
        with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "p210.sqlite") as base:
            path = "/api/integrations/import-spec"
            before = call(base, "/api/integrations/packages")["packages"]
            for save in (False, True):
                for bad in (mock.duplicate, mock.valid.replace('"url":', '"url": null, "\\u0075rl":')):
                    reply = call(base, path, method="POST", status=400,
                                 payload={"spec": bad, "save": save})
                    assert "duplicate JSON object key" in reply["message"], reply
                    assert "private-label" not in reply["message"], reply
                    raw_refusal(base, '{"spec":' + bad + ', "save":' + json.dumps(save) + '}')
                raw_refusal(base, '{"spec":' + mock.valid + ', "save":true, "save":false}')
                reply = call(base, path, method="POST", status=400,
                             payload={"url": origin + "/duplicate", "save": save})
                assert "duplicate JSON object key" in reply["message"], reply
                assert "private-label" not in reply["message"], reply
            assert call(base, "/api/integrations/packages")["packages"] == before
            assert mock.seen == ["/duplicate", "/duplicate"], mock.seen
            for source in ({"spec": mock.valid}, {"spec": spec}):
                result = call(base, path, method="POST", payload={**source, "save": False})
                assert result["operations"][0]["name"] == "listItems", result
            accepted = call(base, path, method="POST", status=201,
                            payload={"url": origin + "/valid"})
            node = {"id": "list", **accepted["operations"][0]["node"]}
            node["http"]["allow_private_hosts"] = True
            call(base, "/api/workflows", method="POST", status=201,
                 payload={"workflow": chain("p210-json", [node]), "expected_revision": None})
            run = run_to_end(base, "p210-json", {})
            assert run["state"] == "succeeded", run
            assert "phase210-item" in json.dumps(step(run, "list")["output"])
            thread = call(base, "/api/chat/sessions", method="POST", status=201,
                          payload={"mode": "workflow", "workflow_id": "p210-json", "title": "Imported action"})
            turn = call(base, f"/api/chat/sessions/{thread['id']}/messages",
                        method="POST", payload={"content": "List items"})
            linked = call(base, f"/api/runs/{turn['assistant']['run_id']}")
            assert linked["state"] == "succeeded", linked
            assert "phase210-item" in json.dumps(step(linked, "list")["output"])
            assert mock.seen == ["/duplicate", "/duplicate", "/valid", "/items", "/items"], mock.seen
    finally:
        if previous is None:
            os.environ.pop("REDDINGTON_ALLOW_LOCAL_WEB_EXTRACT", None)
        else:
            os.environ["REDDINGTON_ALLOW_LOCAL_WEB_EXTRACT"] = previous
        mock.shutdown()
        mock.server_close()
    print("phase 210 JSON duplicate rejection and valid graph/chat action passed")


if __name__ == "__main__":
    main()
