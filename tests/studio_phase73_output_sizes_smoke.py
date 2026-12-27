"""A long page, a long response and a large table are cut to what a step may hand on and say so."""
import base64
import json
import os
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, step

LIMIT = 65_536
SCRIPT = "日本語のテキスト "
PAGES = {
    # 10,900 characters in 32,700 bytes: under what the node reads, and it used to take
    # 65,400 bytes once every character was escaped.
    "/wide": ("text/plain", ("漢字かな交じり文。" * 1300)[:10_900]),
    "/long-text": ("text/plain", "line of plain text\n" * 12_000),
    "/long-json": ("application/json", json.dumps({"rows": ["x" * 100] * 2_000})),
    "/page": ("text/html", "<html><head><title>Long</title></head><body><article><p>" + SCRIPT * 9_000
              + "</p><a href=\"data:text/plain," + "A" * 9_000 + "\">blob</a><a href=\"/next\">" + "label " * 400
              + "</a></article></body></html>"),
    "/plain-page": ("text/html", "<html><body><article><p>" + "plain words here " * 6_000 + "</p></article></body></html>"),
}
hits = {}


class Site(BaseHTTPRequestHandler):
    def log_message(self, *args):
        return

    def do_GET(self):
        hits[self.path] = hits.get(self.path, 0) + 1
        kind, text = PAGES.get(self.path, ("text/plain", "ok"))
        body = text.encode()
        self.send_response(200)
        self.send_header("Content-Type", kind + "; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def ran(base, name, node, payload=None):
    call(base, "/api/workflows", method="POST", status=201,
         payload={"expected_revision": None, "workflow": chain(name, [node])})
    run = run_to_end(base, name, payload or {})
    return run, step(run, node["id"])


def fits(output):
    return len(json.dumps(output, ensure_ascii=False, separators=(",", ":")).encode()) <= LIMIT


def http_node(url):
    # No retry policy of its own: only a passing fault is tried again.
    return {"id": "get", "kind": "http",
            "http": {"method": "GET", "url": url, "timeout_ms": 5000, "allow_private_hosts": True}}


def http_responses(base, site):
    run, got = ran(base, "p73-wide", http_node(site + "/wide"))
    assert run["state"] == "succeeded" and got["output"]["body_json_or_text"] == PAGES["/wide"][1], run["state"]
    assert "truncated" not in got["output"], got["output"].keys()

    # A text longer than is read comes back cut, once. It used to be asked for again for every retry.
    run, got = ran(base, "p73-long-text", http_node(site + "/long-text"))
    body = got["output"]["body_json_or_text"]
    assert run["state"] == "succeeded" and got["attempt"] == 1 and hits["/long-text"] == 1, (run["state"], hits)
    assert got["output"]["truncated"] is True and got["output"]["truncated_fields"] == ["body_json_or_text"], got["output"].keys()
    assert len(body) == 32_768 and PAGES["/long-text"][1].startswith(body), len(body)

    # Half a JSON document is of no use: the step fails with the reason. It is not a passing
    # fault, so it is not tried again (a retry policy on the node itself still applies).
    run, got = ran(base, "p73-long-json", http_node(site + "/long-json"))
    assert run["state"] == "dead_letter" and got["attempt"] == 1 and hits["/long-json"] == 1, (run["state"], got, hits)
    assert got["failure"].startswith("invalid_output: the response is larger than the 32 KiB"), got["failure"]

    # What the run already carries counts: the body is cut to what is left.
    run, got = ran(base, "p73-carried", http_node(site + "/long-text"), {"carried": "c" * 45_000})
    output = got["output"]
    assert run["state"] == "succeeded" and fits(output) and output["carried"] == "c" * 45_000, run["state"]
    assert output["truncated"] is True and 10_000 < len(output["body_json_or_text"]) < 21_000, len(output["body_json_or_text"])


def pages(base, site):
    def extract(mode, chars, path="/page"):
        return {"id": "page", "kind": "web_extract", "retry": {"max_retries": 0, "backoff_ms": 10},
                "web_extract": {"url": site + path, "mode": mode, "max_chars": chars}}

    # The default size, for a page that is not in ASCII: this failed the step.
    run, got = ran(base, "p73-page-default", extract("markdown", 12_000))
    output = got["output"]
    assert run["state"] == "succeeded" and fits(output), run["state"]
    assert len(output["markdown"]) == 12_000 and SCRIPT * 3 in output["markdown"][:200], output["markdown"][:80]
    assert output["truncated"] is True and output["truncated_fields"] == ["text"], output["truncated_fields"]
    # One address longer than is kept is left out; a long label is cut.
    assert all(len(link["href"]) <= 2_000 and len(link["text"]) <= 300 for link in output["links"]), output["links"]
    assert [link["href"] for link in output["links"]] == [site + "/next"], [link["href"][:60] for link in output["links"]]

    # The largest size: the form that was asked for is the one that is kept.
    run, got = ran(base, "p73-page-markdown", extract("markdown", 48_000))
    output = got["output"]
    assert run["state"] == "succeeded" and fits(output) and len(output["markdown"]) > 15_000, run["state"]
    assert len(output["markdown"]) > len(output["text"]) and "markdown" in output["truncated_fields"], output["truncated_fields"]
    run, got = ran(base, "p73-page-text", extract("text", 48_000))
    output = got["output"]
    assert run["state"] == "succeeded" and fits(output) and len(output["text"]) > len(output["markdown"]), run["state"]

    run, got = ran(base, "p73-page-plain", extract("markdown", 48_000, "/plain-page"))
    output = got["output"]
    assert run["state"] == "succeeded" and len(output["markdown"]) == 48_000 and output["truncated_fields"] == ["text"], output.get("truncated_fields")

    # A page that fits is handed on whole, with no note.
    run, got = ran(base, "p73-page-small", extract("markdown", 2_000, "/plain-page"))
    assert run["state"] == "succeeded" and "truncated" not in got["output"], got["output"].keys()


def tables(base):
    rows = "name,notes\n" + "".join(f"row{index},{'n' * 300}\n" for index in range(200))
    uploaded = call(base, "/api/files/upload", method="POST", payload={
        "filename": "big.csv", "mime_type": "text/csv", "content_base64": base64.b64encode(rows.encode()).decode()})
    file_id = (uploaded.get("file") or uploaded)["id"]

    def media(mode):
        return {"id": "file", "kind": "media", "retry": {"max_retries": 0, "backoff_ms": 10},
                "media": {"file_id": file_id, "mode": mode, "max_chars": 12_000}}

    # A table of 200 rows failed the step: its rows were handed on three times over.
    run, got = ran(base, "p73-table", media("parse_table"))
    table = got["output"]
    assert run["state"] == "succeeded" and fits(table) and table["truncated"] is True, run["state"]
    assert len(table["records"]) >= 190 and table["records"][0] == {"name": "row0", "notes": "n" * 300}, len(table["records"])
    assert "records" not in table["meta"] and "meta" in table["truncated_fields"], table["truncated_fields"]

    # The mode decides what is kept longest: the text here, the rows above.
    run, got = ran(base, "p73-text", media("extract_text"))
    text = got["output"]
    assert run["state"] == "succeeded" and fits(text), run["state"]
    assert len(text["text"]) == 12_000 and len(text["records"]) < len(table["records"]), (len(text["text"]), len(text["records"]))
    assert len(table["text"]) < len(text["text"]), len(table["text"])

    # A prompt the run brought itself is never cut.
    run, got = ran(base, "p73-own-prompt", media("extract_text"), {"prompt": "p" * 30_000})
    assert run["state"] == "succeeded" and got["output"]["prompt"] == "p" * 30_000 and fits(got["output"]), run["state"]


def main():
    binary = test_binary()
    server = ThreadingHTTPServer(("127.0.0.1", 0), Site)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    site = f"http://127.0.0.1:{server.server_address[1]}"
    os.environ["REDDINGTON_ALLOW_LOCAL_WEB_EXTRACT"] = "1"
    try:
        with TemporaryDirectory() as tmp, launch(binary, Path(tmp) / "sizes.sqlite") as base:
            http_responses(base, site)
            pages(base, site)
            tables(base)
    finally:
        server.shutdown()
    print(json.dumps({"studio_phase73_output_sizes": "passed"}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
