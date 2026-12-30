"""HTTP by item reuses the real worker's network path and admission policy."""

from copy import deepcopy
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
from tempfile import TemporaryDirectory
from threading import Thread
import time

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step


class Site(BaseHTTPRequestHandler):
    def do_GET(self):
        self.server.seen.append(self.path)
        delay = getattr(self.server, "delays", {}).get(self.path, 0.0)
        if delay:
            time.sleep(delay)
        payload = {"path": self.path}
        size = getattr(self.server, "body_sizes", {}).get(self.path, 0)
        if size:
            payload["large"] = "v" * size
        body = json.dumps(payload).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        try:
            self.wfile.write(body)
        except (BrokenPipeError, ConnectionResetError):
            pass

    def log_message(self, *_args):
        pass


def workflow(key, url, private=True):
    return {**chain(key, [{
        "id": "read", "kind": "http", "execute_once": True, "always_output_data": True,
        "http": {"method": "GET", "url": url + "/{{input.slug}}",
                 "allow_private_hosts": private, "timeout_ms": 2000},
    }], schema=32), "item_mode": True}


def exercise(base, site):
    url = f"http://127.0.0.1:{site.server_address[1]}"
    native = workflow("item-read", url)
    save(base, native)
    result = run_to_end(base, "item-read", {"items": [{"slug": "first"}, {"slug": "second"}]})
    assert result["state"] == "succeeded" and site.seen == ["/first"], result
    item, = result["output"]["read"]["items"]
    assert item["json"]["body_json_or_text"] == {"path": "/first"}, item
    assert item["paired"] == [{"node": "start", "port": "main", "index": 0}], item
    empty = run_to_end(base, "item-read", {"items": []})
    assert empty["output"]["read"]["items"] == [{"json": {}, "paired": []}], empty
    assert site.seen == ["/first"], site.seen

    save(base, workflow("item-private-denied", url, private=False))
    rejected = run_to_end(base, "item-private-denied", {"items": [{"slug": "private"}]})
    assert rejected["state"] == "dead_letter", rejected
    assert step(rejected, "read")["failure"] == "invalid_output", rejected
    assert site.seen == ["/first"], site.seen

    for index, overrides in enumerate((
        {"body_text": "body"},
        {"pagination": {"mode": "link_header"}},
        {"response_file": {}},
    )):
        invalid = deepcopy(native)
        invalid["id"] = f"item-read-invalid-{index}"
        invalid["nodes"][1]["http"].update(overrides)
        save(base, invalid, status=400)
    without_once = workflow("item-write-without-once", url)
    del without_once["nodes"][1]["execute_once"]
    without_once["nodes"][1]["http"]["method"] = "POST"
    save(base, without_once, status=400)

    imported = call(base, "/api/integrations/n8n/convert", method="POST", payload={"workflow": {
        "name": "Item GET import",
        "nodes": [
            {"name": "Start", "type": "n8n-nodes-base.manualTrigger", "parameters": {}},
            {"name": "Read", "type": "n8n-nodes-base.httpRequest", "executeOnce": True,
             "alwaysOutputData": True, "parameters": {"method": "GET", "url": "https://example.invalid/items"}},
        ],
        "connections": {"Start": {"main": [[{"node": "Read", "index": 0}]]}},
    }})
    result = imported["workflow"]
    assert imported["report"]["valid"] and result["item_mode"] and result["permission_mode"] == "plan"
    fetch = next(node for node in result["nodes"] if node["id"] == "read")
    assert fetch["execute_once"] and fetch["always_output_data"] and fetch["http"]["method"] == "GET"


if __name__ == "__main__":
    with TemporaryDirectory() as folder, ThreadingHTTPServer(("127.0.0.1", 0), Site) as site:
        site.seen = []
        worker = Thread(target=site.serve_forever, daemon=True)
        worker.start()
        try:
            with launch(test_binary(), Path(folder) / "item-read.sqlite") as base:
                exercise(base, site)
        finally:
            site.shutdown()
            worker.join(timeout=3)
    print(json.dumps({"studio_phase211_http_item_read": "passed"}))
