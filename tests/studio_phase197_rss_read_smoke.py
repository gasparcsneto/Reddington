"""Read bounded RSS and Atom fixtures through Web Extract and web_fetch."""

from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import threading
from unittest.mock import patch

from server_harness import launch, test_binary
from studio_phase52_run_ceilings_smoke import call, chain, run_to_end, save
from studio_phase183_thread_title_smoke import provider, thread

LOCAL = "REDDINGTON_ALLOW_LOCAL_WEB_EXTRACT"
FLOW = "phase197-feed"
RSS = """<rss version="2.0"><channel><title>Lab Briefing</title>
<item><title>Release evidence</title><link>/release</link><guid>evidence-1</guid><pubDate>Thu, 10 Sep 2026 12:00:00 GMT</pubDate></item>
<item><title>Second entry</title><link>file:///feed-fixture</link></item>
</channel></rss>"""
ATOM = """<feed xmlns="http://www.w3.org/2005/Atom"><title>Atom Lab</title><entry>
<title>New study</title><id>tag:fixture:1</id><updated>2026-09-10T12:00:00Z</updated>
<link rel="enclosure" href="/media"/><link href="/study"/></entry></feed>"""


@contextmanager
def feed_server():
    class Fixture(BaseHTTPRequestHandler):
        fetched = []
        model_input = []

        def log_message(self, *args):
            pass

        def send(self, body, content_type):
            self.send_response(200)
            self.send_header("Content-Type", content_type)
            self.send_header("Content-Length", str(len(body)))
            try:
                self.end_headers()
                self.wfile.write(body)
            except (BrokenPipeError, ConnectionResetError):
                pass

        def do_GET(self):
            self.fetched.append((self.path, self.headers.get("Accept")))
            if self.path == "/large":
                body = "<rss><channel>" + "x" * 530_000 + "</channel></rss>"
            else:
                body = RSS
            self.send(body.encode(), "application/rss+xml")

        def do_POST(self):
            request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            self.model_input.append(request["messages"])
            if len(self.model_input) == 1:
                reply = json.dumps({"tool": "web_fetch", "arguments": {
                    "url": f"http://127.0.0.1:{self.server.server_port}/feed", "mode": "feed"}})
            else:
                reply = "Feed read by the agent."
            body = json.dumps({"choices": [{"message": {"role": "assistant", "content": reply}}]}).encode()
            self.send(body, "application/json")

    server = ThreadingHTTPServer(("127.0.0.1", 0), Fixture)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        yield Fixture, f"http://127.0.0.1:{server.server_port}"
    finally:
        server.shutdown()
        server.server_close()


def reader(**binding):
    return {"id": "reader", "kind": "web_extract", "position": {"x": 330, "y": 135},
            "web_extract": {"mode": "feed", **binding}}


def preview(base, **fields):
    return call(base, "/api/nodes/web_extract/test", method="POST", payload={"mode": "feed", **fields})


def entries(run, node="reader"):
    return next(step for step in run["steps"] if step["node_id"] == node)["output"]["feed_entries"]


def main():
    with TemporaryDirectory() as folder, feed_server() as (fixture, source), patch.dict(os.environ):
        binary = test_binary()
        path = Path(folder) / "feed.sqlite"
        os.environ.pop(LOCAL, None)
        with launch(binary, path) as base:
            assert preview(base, url=source + "/feed")["ok"] is False
            assert fixture.fetched == []
            atom = preview(base, url="https://example.invalid/feed", html_input=ATOM)
            assert atom["output"]["feed_entries"] == [{"id": "tag:fixture:1", "title": "New study",
                "link": "https://example.invalid/study", "published": "2026-09-10T12:00:00Z"}], atom
            for html in ("<html/>", "<!DOCTYPE rss []>" + RSS,
                         "<rss><channel>" + "<r>" * 36 + "</r>" * 36 + "</channel></rss>"):
                assert preview(base, html_input=html)["ok"] is False
            assert preview(base, html_input=RSS, selector="article")["ok"] is False
            long_feed = "<rss><channel>" + "<item><title>Lab</title></item>" * 21 + "</channel></rss>"
            assert len(preview(base, html_input=long_feed)["output"]["feed_entries"]) == 20
            graph = chain(FLOW, [reader(html_input=RSS)])
            graph["nodes"][0]["position"] = {"x": 60, "y": 135}
            save(base, graph)
            if "--browser" in sys.argv:
                subprocess.run(["node", str(Path(__file__).parent / "e2e" / "phase197_rss_read.cjs")],
                               check=True, timeout=65, env={**os.environ, "REDDINGTON_PHASE197_BASE": base})
                print(json.dumps({"studio_phase197_rss_read_browser": "passed"}))
                return
            assert [row["title"] for row in entries(run_to_end(base, FLOW))] == ["Release evidence", "Second entry"]

        os.environ[LOCAL] = "1"  # Both processes are local fixtures in an isolated network.
        with launch(binary, path) as base:
            fetched = preview(base, url=source + "/feed")["output"]["feed_entries"]
            assert fetched[0]["link"] == source + "/release" and fetched[1]["link"] == "", fetched
            assert fixture.fetched == [("/feed", "application/rss+xml,application/atom+xml,application/xml,text/xml")]
            assert preview(base, url=source + "/large")["ok"] is False

            provider(base, "p197", source + "/v1")
            agent_workflow = "phase197-feed-agent"
            save(base, chain(agent_workflow, [{"id": "worker", "kind": "agent", "agent": {
                "provider_id": "p197", "harness": "openai_compatible", "prompt": "Read the fixture feed.",
                "output_field": "reply", "allowed_tools": ["web_fetch"]}}]))
            session = thread(base, mode="workflow", workflow_id=agent_workflow, provider_id=None)
            chat = call(base, f"/api/chat/sessions/{session}/messages", method="POST", payload={"content": "Read."})
            assert chat["assistant"]["content"] == "Feed read by the agent.", chat
            assert len(fixture.model_input) == 2 and "feed_entries" in json.dumps(fixture.model_input[1]), fixture.model_input
            assert [request[0] for request in fixture.fetched] == ["/feed", "/large", "/feed"], fixture.fetched
    print(json.dumps({"studio_phase197_rss_read": "passed"}))


if __name__ == "__main__":
    main()
