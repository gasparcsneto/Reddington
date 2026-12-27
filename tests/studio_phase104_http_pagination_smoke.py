"""Pagination of the HTTP node against a real server and a local paged API.

One step asks for page after page and hands on the items of all of them. The
node's credential goes with every page and to no other host, an API that goes
in circles is stopped, and a run's time ceiling drops a paged step half-way.
"""
import json
import os
import sqlite3
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.parse import parse_qs, urlsplit
from urllib.request import Request, urlopen

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform

TOKEN = "env-token-p104-from-the-environment"
ROWS = [{"id": number, "name": f"row {number}"} for number in range(1, 8)]
seen = []
elsewhere_seen = []
LOCK = threading.Lock()


class PagedApi(BaseHTTPRequestHandler):
    """Seven rows, served the five ways an API pages them. Notes every request."""

    def log_message(self, *args):
        return

    def reply(self, body, status=200, headers=()):
        encoded = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(encoded)))
        for name, value in headers:
            self.send_header(name, value)
        self.end_headers()
        self.wfile.write(encoded)

    def do_GET(self):
        parts = urlsplit(self.path)
        query = {name: values[-1] for name, values in parse_qs(parts.query).items()}
        with LOCK:
            seen.append({"path": parts.path, "query": query, "at": time.monotonic(),
                         "authorization": self.headers.get("Authorization")})
        host = f"http://127.0.0.1:{self.server.server_address[1]}"
        if self.headers.get("Authorization") != f"Bearer {TOKEN}":
            return self.reply({"error": "no credential"}, 401)
        if parts.path == "/pages":
            page, per = int(query.get("page", 1)), int(query.get("per", 2))
            return self.reply({"data": ROWS[(page - 1) * per:page * per], "page": page})
        if parts.path == "/offset":
            offset, limit = int(query.get("offset", 0)), int(query.get("limit", 3))
            return self.reply(ROWS[offset:offset + limit])
        if parts.path == "/cursor":
            at = int(query.get("after", "c0")[1:])
            rows = ROWS[at:at + 3]
            return self.reply({"rows": rows, "meta": {"next": f"c{at + 3}" if at + 3 < len(ROWS) else None}})
        if parts.path == "/next":
            page = int(query.get("p", 1))
            # A whole address, then one from the root, then none.
            named = {1: f"{host}/next?p=2", 2: "/next?p=3"}.get(page)
            return self.reply({"items": ROWS[(page - 1) * 3:page * 3], "next": named})
        if parts.path == "/link":
            page = int(query.get("page", 1))
            links = [f'<{host}/link?page=1>; rel="first"']
            if page < 3:
                links.append(f'<{host}/link?page={page + 1}>; rel="next"')
            return self.reply(ROWS[(page - 1) * 3:page * 3], headers=[("Link", ", ".join(links))])
        if parts.path == "/elsewhere":
            return self.reply({"items": ROWS[:2], "next": f"{self.server.other}/stolen?p=2"})
        if parts.path == "/same":
            return self.reply({"data": ROWS[:2]})
        if parts.path == "/big":
            page = int(query.get("page", 1))
            return self.reply([{"page": page, "n": n, "text": "x" * 9_000} for n in range(3)])
        if parts.path == "/breaks":
            page = int(query.get("page", 1))
            if page == 3:
                return self.reply({"error": "the third page is broken"}, 500)
            return self.reply({"data": [{"page": page}]})
        if parts.path == "/endless":
            page = int(query.get("page", 1))
            return self.reply([{"page": page}])
        if parts.path == "/keys":
            return self.reply([{"id": 1, "note": "sk-abcdefghijklmnopqrstuvwxyz0123456789"}] if query.get("page") == "1" else [])
        return self.reply({"error": "unknown"}, 404)


class Elsewhere(BaseHTTPRequestHandler):
    """Another host. Nothing of a paged request may arrive here."""

    def log_message(self, *args):
        return

    def do_GET(self):
        with LOCK:
            elsewhere_seen.append({"path": self.path, "authorization": self.headers.get("Authorization")})
        self.send_response(200)
        self.send_header("Content-Length", "2")
        self.end_headers()
        self.wfile.write(b"[]")


def paged(api, path, pagination, **more):
    return {"id": "fetch", "kind": "http", "retry": {"max_retries": 0, "backoff_ms": 10},
            "http": {"method": "GET", "url": api + path, "auth_env_var": "P104_TOKEN", "allow_private_hosts": True,
                     "timeout_ms": 5000, "pagination": pagination, **more}}


def fetched(base, identity, node, limits=None):
    """Saves a workflow with this paged node and a step after it, runs it, and returns the run and the requests it made."""
    workflow = chain(identity, [node, transform("keep", operation="pick", keys=["items", "pages", "more"])])
    if limits:
        workflow["limits"] = limits
    save(base, workflow)
    before = len(seen)
    run = run_to_end(base, identity, {"carried": "from the trigger"})
    return run, seen[before:]


def ids(output):
    return [item["id"] for item in output["items"]]


def five_ways(base, api):
    # A page number: the address's own `page` is replaced, `per` is kept, and an empty page ends it.
    run, asked = fetched(base, "p104-pages", paged(api, "/pages?per=2&page=9", {
        "mode": "page_number", "param": "page", "items_path": "data"}))
    out = step(run, "fetch")["output"]
    assert run["state"] == "succeeded" and ids(out) == [1, 2, 3, 4, 5, 6, 7], out
    assert (out["pages"], out["page_stop"], out["more"], out["status"], out["ok"]) == (5, "end", False, 200, True), out
    assert [item["query"] for item in asked] == [{"per": "2", "page": str(n)} for n in range(1, 6)], asked
    # Every page was asked for with the node's credential.
    assert all(item["authorization"] == f"Bearer {TOKEN}" for item in asked), asked
    # The items replace the body, what the run carried is kept, and the next step reads the items.
    assert "body_json_or_text" not in out and out["carried"] == "from the trigger", out
    kept = step(run, "keep")["output"]
    assert ids(kept) == [1, 2, 3, 4, 5, 6, 7] and kept["pages"] == 5, kept

    # An offset moves by the page size; the response itself is the list.
    run, asked = fetched(base, "p104-offset", paged(api, "/offset?limit=3", {
        "mode": "offset", "param": "offset", "step": 3}))
    out = step(run, "fetch")["output"]
    assert ids(out) == [1, 2, 3, 4, 5, 6, 7] and (out["pages"], out["page_stop"]) == (4, "end"), out
    assert [item["query"]["offset"] for item in asked] == ["0", "3", "6", "9"], asked

    # A cursor from the response goes into the next request, until the response names none.
    run, asked = fetched(base, "p104-cursor", paged(api, "/cursor", {
        "mode": "cursor", "param": "after", "next_path": "meta.next", "items_path": "rows"}))
    out = step(run, "fetch")["output"]
    assert ids(out) == [1, 2, 3, 4, 5, 6, 7] and (out["pages"], out["page_stop"]) == (3, "end"), out
    assert [item["query"].get("after") for item in asked] == [None, "c3", "c6"], asked

    # The next address in the response: whole, then from the root, then none.
    run, asked = fetched(base, "p104-next", paged(api, "/next", {
        "mode": "next_url", "next_path": "next", "items_path": "items"}))
    out = step(run, "fetch")["output"]
    assert ids(out) == [1, 2, 3, 4, 5, 6, 7] and (out["pages"], out["page_stop"]) == (3, "end"), out
    assert [item["query"].get("p") for item in asked] == [None, "2", "3"], asked

    # The Link header.
    run, asked = fetched(base, "p104-link", paged(api, "/link", {"mode": "link_header"}))
    out = step(run, "fetch")["output"]
    assert ids(out) == [1, 2, 3, 4, 5, 6, 7] and (out["pages"], out["page_stop"]) == (3, "end"), out
    assert [item["query"].get("page") for item in asked] == [None, "2", "3"], asked
    assert out["headers_subset"]["Link"].endswith('rel="first"'), out["headers_subset"]


def where_it_stops(base, api):
    # The page ceiling: the API has more and the output says so.
    run, asked = fetched(base, "p104-ceiling", paged(api, "/pages?per=2", {
        "mode": "page_number", "param": "page", "items_path": "data", "max_pages": 2}))
    out = step(run, "fetch")["output"]
    assert ids(out) == [1, 2, 3, 4] and (out["pages"], out["page_stop"], out["more"]) == (2, "max_pages", True), out
    assert len(asked) == 2, asked

    # Items that no longer fit a step's output: the step keeps what fits and says there is more.
    run, asked = fetched(base, "p104-big", paged(api, "/big", {"mode": "page_number", "param": "page"}))
    out = step(run, "fetch")["output"]
    assert run["state"] == "succeeded", run
    assert (out["page_stop"], out["more"]) == ("size", True) and 4 <= len(out["items"]) <= 6, (out["pages"], len(out["items"]))
    assert len(json.dumps(out)) <= 65_536 and len(asked) == out["pages"] <= 3, (len(json.dumps(out)), asked)

    # A page that answers 500 ends the pages: what was read is kept, and the status and body are that page's.
    run, asked = fetched(base, "p104-breaks", paged(api, "/breaks", {
        "mode": "page_number", "param": "page", "items_path": "data"}))
    out = step(run, "fetch")["output"]
    assert run["state"] == "succeeded" and len(asked) == 3, (run["state"], asked)
    assert (out["status"], out["ok"], out["pages"], out["page_stop"], out["more"]) == (500, False, 3, "status", False), out
    assert out["items"] == [{"page": 1}, {"page": 2}] and out["body_json_or_text"] == {"error": "the third page is broken"}, out

    # A pause between two requests is kept.
    run, asked = fetched(base, "p104-pause", paged(api, "/pages?per=4", {
        "mode": "page_number", "param": "page", "items_path": "data", "interval_ms": 400}))
    gaps = [later["at"] - earlier["at"] for earlier, later in zip(asked, asked[1:])]
    assert len(asked) == 3 and all(gap >= 0.38 for gap in gaps), gaps

    # A key among the items is redacted like anywhere else in a step's output.
    run, _ = fetched(base, "p104-keys", paged(api, "/keys", {"mode": "page_number", "param": "page"}))
    text = json.dumps(run)
    assert run["state"] == "succeeded" and "sk-abcdefghijklmnopqrstuvwxyz0123456789" not in text, text[:600]


def what_is_refused(base, api):
    # The next page on another host: the step fails, and nothing was sent there.
    run, asked = fetched(base, "p104-elsewhere", paged(api, "/elsewhere", {
        "mode": "next_url", "next_path": "next", "items_path": "items"}))
    failed = step(run, "fetch")
    assert run["state"] == "dead_letter" and "another host" in failed["failure"], failed
    assert failed["failure"].startswith("invalid_output: page 1:"), failed["failure"]
    assert len(asked) == 1 and elsewhere_seen == [], (asked, elsewhere_seen)

    # An API that answers the same page for ever is stopped at the second page.
    run, asked = fetched(base, "p104-same", paged(api, "/same", {
        "mode": "page_number", "param": "page", "items_path": "data"}))
    failed = step(run, "fetch")
    assert run["state"] == "dead_letter" and "same items as the page before" in failed["failure"], failed
    assert len(asked) == 2, asked

    # The list is not where the node says: said on the first page.
    run, asked = fetched(base, "p104-nolist", paged(api, "/pages", {
        "mode": "page_number", "param": "page", "items_path": "rows"}))
    failed = step(run, "fetch")
    assert run["state"] == "dead_letter" and "no list at `rows`" in failed["failure"], failed
    assert len(asked) == 1, asked

    # Settings the server refuses when the workflow is saved.
    for pagination, method in (
            ({"mode": "page_number"}, "GET"),
            ({"mode": "page_number", "param": "page", "max_pages": 51}, "GET"),
            ({"mode": "page_number", "param": "page", "max_pages": 0}, "GET"),
            ({"mode": "page_number", "param": "a b"}, "GET"),
            ({"mode": "offset", "param": "offset"}, "GET"),
            ({"mode": "cursor", "param": "after"}, "GET"),
            ({"mode": "next_url", "next_path": "a..b"}, "GET"),
            ({"mode": "link_header", "param": "page"}, "GET"),
            ({"mode": "link_header", "interval_ms": 5001}, "GET"),
            ({"mode": "link_header"}, "DELETE"),
            ({"mode": "link_header"}, "PUT")):
        node = paged(api, "/pages", pagination, method=method)
        save(base, chain("p104-refused", [node]), status=400)
    # A mode or a setting that does not exist is not read at all.
    for unknown in ({"mode": "pages"}, {"mode": "link_header", "pages": 3}, {"mode": "link_header", "max_pages": 2.5}):
        body = json.dumps({"workflow": chain("p104-refused", [paged(api, "/pages", unknown)]), "expected_revision": None})
        try:
            urlopen(Request(base + "/api/workflows", body.encode(), {"Content-Type": "application/json"}, method="POST"), timeout=20)
            raise AssertionError(("saved with an unknown pagination setting", unknown))
        except HTTPError as error:
            assert error.code == 422, (unknown, error.code)
    call(base, "/api/workflows/p104-refused", status=404)


def one_request_is_unchanged(base, api):
    """A node without pagination sends one request and answers as before; the Link header is now among its headers."""
    node = {"id": "fetch", "kind": "http", "http": {
        "method": "GET", "url": api + "/link", "auth_env_var": "P104_TOKEN", "allow_private_hosts": True, "timeout_ms": 5000}}
    save(base, chain("p104-single", [node]))
    before = len(seen)
    run = run_to_end(base, "p104-single", {})
    out = step(run, "fetch")["output"]
    assert run["state"] == "succeeded" and len(seen) == before + 1, run
    assert [item["id"] for item in out["body_json_or_text"]] == [1, 2, 3], out
    assert "items" not in out and "pages" not in out and "more" not in out, out
    assert "rel=\"next\"" in out["headers_subset"]["Link"], out["headers_subset"]
    # What is saved reads back with its pagination.
    stored = call(base, "/api/workflows/p104-link")
    stored = stored.get("workflow", stored)
    assert stored["nodes"][1]["http"]["pagination"] == {"mode": "link_header", "max_pages": 10}, stored["nodes"][1]


def time_ceiling_drops_the_pages(base, api):
    """A paged step that would take 50 s under a 2 s ceiling: the run stops and the requests stop with it."""
    workflow = chain("p104-timed", [paged(api, "/endless", {
        "mode": "page_number", "param": "page", "max_pages": 50, "interval_ms": 1000})])
    workflow["limits"] = {"max_seconds": 2}
    save(base, workflow)
    before = len(seen)
    began = time.monotonic()
    run = run_to_end(base, "p104-timed", {})
    took = time.monotonic() - began
    assert run["state"] == "dead_letter" and step(run, "fetch")["failure"] == "run_limit_time", run
    assert took < 6, took
    time.sleep(2.5)
    asked = len(seen) - before
    assert 2 <= asked <= 5, asked
    time.sleep(1.5)
    assert len(seen) - before == asked, "requests went on after the run was stopped"


def converter_says_so(base):
    export = {"name": "Paged in n8n", "nodes": [
        {"name": "Start", "type": "n8n-nodes-base.manualTrigger", "parameters": {}},
        {"name": "Fetch", "type": "n8n-nodes-base.httpRequest", "parameters": {
            "url": "https://api.example.com/items",
            "options": {"pagination": {"pagination": {"paginationMode": "responseContainsNextURL", "nextURL": "={{ $response.body.next }}"}}}}}],
        "connections": {"Start": {"main": [[{"node": "Fetch", "type": "main", "index": 0}]]}}}
    converted = call(base, "/api/integrations/n8n/convert", method="POST", payload={"workflow": export})
    reasons = " | ".join(item["reason"] for item in converted["report"]["pending"])
    assert "pagination is not converted" in reasons, converted["report"]
    assert "pagination" not in json.dumps(converted["workflow"]), converted["workflow"]


def main():
    other = ThreadingHTTPServer(("127.0.0.1", 0), Elsewhere)
    site = ThreadingHTTPServer(("127.0.0.1", 0), PagedApi)
    site.other = f"http://127.0.0.1:{other.server_address[1]}"
    for server in (site, other):
        threading.Thread(target=server.serve_forever, daemon=True).start()
    api = f"http://127.0.0.1:{site.server_address[1]}"
    saved = {name: os.environ.get(name) for name in ("P104_TOKEN", "REDDINGTON_AUTH_FILE", "REDDINGTON_RUN_MAX_SECONDS")}
    os.environ["P104_TOKEN"] = TOKEN
    os.environ.pop("REDDINGTON_AUTH_FILE", None)
    os.environ.pop("REDDINGTON_RUN_MAX_SECONDS", None)
    try:
        with TemporaryDirectory() as tmp:
            database = Path(tmp) / "pages.sqlite"
            with launch(test_binary(), database) as base:
                five_ways(base, api)
                where_it_stops(base, api)
                what_is_refused(base, api)
                one_request_is_unchanged(base, api)
                time_ceiling_drops_the_pages(base, api)
                converter_says_so(base)
            assert sqlite3.connect(database).execute("pragma user_version").fetchone()[0] == 71
            # The credential is in no file of the database; its variable's name is.
            files = b"".join(path.read_bytes() for path in Path(tmp).glob("pages.sqlite*"))
            assert TOKEN.encode() not in files and b"P104_TOKEN" in files
        assert elsewhere_seen == [], elsewhere_seen
    finally:
        site.shutdown()
        other.shutdown()
        for name, value in saved.items():
            if value is None:
                os.environ.pop(name, None)
            else:
                os.environ[name] = value
    print("phase 104 http pagination smoke: ok", json.dumps({"requests_sent": len(seen)}))


if __name__ == "__main__":
    main()
