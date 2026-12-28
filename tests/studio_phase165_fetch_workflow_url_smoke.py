"""Phase 165: a workflow document fetched from an address, to read and then import.

A real server and a local file host. The host is on loopback, which the
download refuses unless the instance is told to allow it: the first part
runs without that leave and checks that nothing is requested at all, the
second with it. No address outside this machine is called.
"""
import json
import os
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain
from studio_phase76_webhook_options_smoke import post

CHECKS = 0
SEEN = []
MARK = "p165-private-marker"
LEAVE = "REDDINGTON_ALLOW_LOCAL_WEB_EXTRACT"


def check(condition, detail=None):
    global CHECKS
    CHECKS += 1
    assert condition, detail


def document(workflow_id="p165-shared"):
    workflow = chain(workflow_id, [{"id": "keep", "kind": "set", "fields": {"kept": True}}], schema=26)
    workflow["name"] = "Shared " + workflow_id
    return workflow


def pages():
    plain = document()
    leaking = document("p165-leaking")
    leaking["nodes"][1]["fields"]["kept"] = "sk-" + "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKL"
    broken = document("p165-broken")
    broken["edges"][0]["to"] = "nowhere"
    large = document("p165-large")
    large["nodes"][1]["fields"]["kept"] = "x" * (300 * 1024)
    return {
        "/plain.json": ("application/json", json.dumps(plain)),
        "/bundle.json": ("application/json", json.dumps({"format": "reddington.workflow", "workflow": plain, "revision": 9})),
        "/wrapped.json": ("application/json", json.dumps({"workflow": plain, "expected_revision": None})),
        "/raw.txt": ("text/plain; charset=utf-8", "\ufeff" + json.dumps(plain, indent=2)),
        "/page.html": ("text/html", f"<!doctype html><title>{MARK}</title><p>sign in</p>"),
        "/other.json": ("application/json", json.dumps({MARK: True, "list": [1, 2, 3]})),
        "/n8n.json": ("application/json", json.dumps({"name": "From n8n", "nodes": [], "connections": {}})),
        "/foreign.json": ("application/json", json.dumps({"format": "another.bundle", "workflow": plain})),
        "/leaking.json": ("application/json", json.dumps(leaking)),
        "/broken.json": ("application/json", json.dumps(broken)),
        "/large.json": ("application/json", json.dumps(large)),
        # Too large and served so that the download would hand it on cut rather than refuse it itself.
        "/large.txt": ("text/plain; charset=utf-8", "\ufeff" + json.dumps(large)),
    }


class Host(BaseHTTPRequestHandler):
    PAGES = pages()

    def do_GET(self):
        SEEN.append({"path": self.path, "headers": {name.lower(): value for name, value in self.headers.items()}})
        if self.path == "/moved":
            self.send_response(302)
            self.send_header("Location", "/plain.json")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        found = self.PAGES.get(self.path.split("?")[0])
        if not found:
            self.send_response(404)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        body = found[1].encode()
        self.send_response(200)
        self.send_header("Content-Type", found[0])
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        SEEN.append({"path": self.path, "method": "POST"})
        self.send_response(405)
        self.send_header("Content-Length", "0")
        self.end_headers()

    def log_message(self, *args):
        pass


def fetch(base, url, status=200):
    return call(base, "/api/workflows/fetch-url", method="POST", payload={"url": url}, status=status)


def refused(base, url, word):
    status, text = post(base, "/api/workflows/fetch-url", {"url": url})
    check(status in (400, 422) and word in text, (url, status, text[:300]))
    check(MARK not in text, text[:300])
    return text


def ids(base):
    return sorted(item["id"] for item in call(base, "/api/workflows"))


def main():
    host = ThreadingHTTPServer(("127.0.0.1", 0), Host)
    threading.Thread(target=host.serve_forever, daemon=True).start()
    here = f"http://127.0.0.1:{host.server_address[1]}"
    os.environ.pop(LEAVE, None)
    try:
        with TemporaryDirectory() as tmp:
            database = Path(tmp) / "phase165.sqlite"
            # Without leave to call this machine, no request leaves the server at all.
            with launch(test_binary(), database) as base:
                for url in (here + "/plain.json", f"http://localhost:{host.server_address[1]}/plain.json",
                            f"http://[::1]:{host.server_address[1]}/plain.json", "http://169.254.169.254/latest/meta-data/",
                            "http://10.0.0.8/workflow.json", "http://192.168.1.1/w.json"):
                    refused(base, url, "")
                check(SEEN == [], SEEN)
                # What is not an address to fetch a document from.
                for url in ("", "   ", "workflow.json", "file:///etc/passwd", "ftp://example.com/w.json",
                            "https://user:pass@example.com/w.json", "https://example.com/" + "a" * 2100,
                            "javascript:alert(1)"):
                    refused(base, url, "")
                status, text = post(base, "/api/workflows/fetch-url", {"url": here + "/plain.json", "import": True})
                check(status in (400, 422), (status, text))
                status, text = post(base, "/api/workflows/fetch-url", {})
                check(status in (400, 422), (status, text))
                check(SEEN == [], SEEN)

            os.environ[LEAVE] = "1"
            with launch(test_binary(), database) as base:
                before = ids(base)
                plain = document()
                # The three forms a workflow is shared in, and one served as text, come back as the same bundle.
                answers = [fetch(base, here + path) for path in ("/plain.json", "/bundle.json", "/wrapped.json", "/raw.txt")]
                for answer in answers:
                    check(sorted(answer) == ["bundle"], answer)
                    check(answer["bundle"]["format"] == "reddington.workflow" and "revision" not in answer["bundle"], answer)
                    check(answer["bundle"]["workflow"]["id"] == plain["id"] and answer["bundle"]["workflow"]["name"] == plain["name"], answer)
                    check(len(answer["bundle"]["workflow"]["nodes"]) == 2)
                check(all(answer == answers[0] for answer in answers))
                # A redirect on the same host is followed.
                check(fetch(base, here + "/moved") == answers[0])
                # Fetching wrote nothing: importing is another call.
                check(ids(base) == before, ids(base))
                # One GET each, with no credential and no cookie.
                gets = [seen for seen in SEEN if seen["path"] in ("/plain.json", "/bundle.json", "/wrapped.json", "/raw.txt", "/moved")]
                check(len(gets) == 6 and all("method" not in seen for seen in SEEN), SEEN)
                for seen in SEEN:
                    check(not {"authorization", "cookie", "x-reddington-secret", "x-api-key"} & set(seen["headers"]), seen)

                # What is fetched is what the import takes.
                imported = call(base, "/api/workflows/import", method="POST", status=201, payload={"bundle": answers[0]["bundle"]})
                check(imported["workflow"]["id"] == plain["id"] and imported["revision"] == 1, imported)
                check(ids(base) == sorted(before + [plain["id"]]))
                # Fetched again, it is still only handed back; imported again, it is a new workflow, as a pasted bundle would be.
                again = fetch(base, here + "/plain.json")
                check(again == answers[0] and ids(base) == sorted(before + [plain["id"]]))
                second = call(base, "/api/workflows/import", method="POST", status=201, payload={"bundle": again["bundle"]})
                check(second["workflow"]["id"] != plain["id"], second)

                # What is not a workflow is refused, and the refusal does not repeat what was fetched.
                for path in ("/page.html", "/other.json"):
                    refused(base, here + path, "did not answer with a workflow document")
                refused(base, here + "/n8n.json", "n8n workflow export")
                refused(base, here + "/foreign.json", "unsupported workflow bundle format")
                refused(base, here + "/leaking.json", "secret")
                refused(base, here + "/broken.json", "")
                refused(base, here + "/large.json", "size limit")
                refused(base, here + "/large.txt", "size limit")
                refused(base, here + "/missing.json", "HTTP 404")
                refused(base, "http://127.0.0.1:9/plain.json", "could not download the workflow")
                check(len(ids(base)) == len(before) + 2, ids(base))
                # The spec import that shares the download still answers as it did.
                status, text = post(base, "/api/integrations/import-spec", {"url": here + "/missing.json", "save": False})
                check(status == 400 and "could not download the spec: HTTP 404" in text, (status, text))
            with open(database, "rb") as stored:
                check(MARK.encode() not in stored.read())
    finally:
        host.shutdown()
        os.environ.pop(LEAVE, None)
    print(json.dumps({"studio_phase165_fetch_workflow_url": "passed", "checks": CHECKS}))


if __name__ == "__main__":
    sys.exit(main())
