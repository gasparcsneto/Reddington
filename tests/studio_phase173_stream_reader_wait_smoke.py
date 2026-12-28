"""Phase 173: the canvas's stream of a run's live text, and the last event of a
chat or Arena stream, wait for their reader only so long.

A stream of a published workflow or a webhook has waited for a reader who is
connected and not reading for `REDDINGTON_STREAM_READER_WAIT_SECS` at most
since Phase 169. The stream that shows a run's text on the canvas
(`GET /api/runs/{id}/tokens/stream`) and the last event of a chat or Arena
stream now do too.

A reader who never reads cannot be made through a real connection in a way
that is the same on every machine: how much the two ends of a connection
hold before the server has to wait is the operating system's choice. That
case is tested where the body of the response is held directly (the tests
of `token_streams.rs`). Checked here, through the real server set to wait
one second: readers who read get every word and the end of their stream,
also one who stops for longer than the wait while there is room for what is
written; one who hangs up is not counted as one who stalled, and the run
goes on without them. A stand-in model on this machine; nothing leaves it.
"""
import http.client
import json
import os
import sqlite3
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import urlsplit

from server_harness import launch, test_binary
from studio_phase36_streaming_cancel_smoke import call, llm_workflow, named, provider, sse, wait_run

CHECKS = 0
WAIT_SECS = 1
PIECES = 60
PAUSE = 0.05


def check(condition, detail=None):
    global CHECKS
    CHECKS += 1
    assert condition, detail


class Model(BaseHTTPRequestHandler):
    """Writes its answer in pieces, over three seconds."""

    def log_message(self, format, *args):
        return

    def do_POST(self):
        self.rfile.read(int(self.headers.get("Content-Length", "0")))
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        try:
            for index in range(PIECES):
                frame = json.dumps({"choices": [{"delta": {"content": f"w{index} "}}]})
                self.wfile.write(f"data: {frame}\n\n".encode())
                self.wfile.flush()
                time.sleep(PAUSE)
            self.wfile.write(b"data: [DONE]\n\n")
            self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError):
            pass


WHOLE = "".join(f"w{index} " for index in range(PIECES))


def protection(base):
    return call(base, "/api/system/health")["protection"]


def start(base):
    return call(base, "/api/runs", method="POST", status=202,
                payload={"workflow_id": "p173-ask", "input": {}})["run_id"]


def text_of(events):
    return "".join(item.get("delta", item.get("text", "")) for name, item, _ in events if name in {"token", "snapshot"})


def late(base, path, pause, payload=None):
    """Opens a stream, reads nothing for `pause` seconds, then reads it to its end: [(event, data)]."""
    target = urlsplit(base)
    connection = http.client.HTTPConnection(target.hostname, target.port, timeout=60)
    try:
        body = None if payload is None else json.dumps(payload).encode()
        headers = {"Accept": "text/event-stream"}
        if body is not None:
            headers["Content-Type"] = "application/json"
        connection.request("POST" if body else "GET", path, body, headers)
        response = connection.getresponse()
        check(response.status == 200, (path, response.status))
        time.sleep(pause)
        events, name = [], None
        for raw in response:
            line = raw.decode().rstrip("\n")
            if line.startswith("event:"):
                name = line[6:].strip()
            elif line.startswith("data:") and name:
                events.append((name, json.loads(line[5:].strip()), time.monotonic()))
                name = None
        return events
    finally:
        connection.close()


def the_canvas_stream(base):
    # A reader who reads as it comes.
    run = start(base)
    events = sse(base, f"/api/runs/{run}/tokens/stream")
    check(text_of(events) == WHOLE, events[:4])
    check([name for name, _, _ in events][-1] == "end" and named(events, "end")[0]["state"] == "succeeded", events[-2:])
    check(len(named(events, "end")) == 1)
    # One who opens the stream and reads nothing for the whole run, longer than the wait: there
    # was room for what was written, so nothing waited for them, and all of it is there to read.
    run = start(base)
    events = late(base, f"/api/runs/{run}/tokens/stream", PIECES * PAUSE + 2 * WAIT_SECS)
    check(text_of(events) == WHOLE, events[:4])
    check(named(events, "end") == [{"run_id": run, "state": "succeeded"}], events[-2:])
    check(wait_run(base, run)["state"] == "succeeded")
    # Two readers of one run: each gets all of it.
    run = start(base)
    got = {}
    readers = [threading.Thread(target=lambda key=key: got.update({key: sse(base, f"/api/runs/{run}/tokens/stream")}))
               for key in ("one", "two")]
    for reader in readers:
        reader.start()
    for reader in readers:
        reader.join(timeout=40)
    check(set(got) == {"one", "two"}, list(got))
    for events in got.values():
        check(text_of(events) == WHOLE and len(named(events, "end")) == 1, events[-2:])
    # A run that has ended: its text at once, and the end.
    again = sse(base, f"/api/runs/{run}/tokens/stream")
    check(named(again, "end") == [{"run_id": run, "state": "succeeded"}], again)
    call(base, "/api/runs/999999/tokens/stream", status=404)


def one_who_hangs_up(base):
    """Leaves after the first words: not waited for, not counted as stalled, and the run goes on."""
    before = protection(base)["counters"]["streams_stalled"]
    run = start(base)
    target = urlsplit(base)
    connection = http.client.HTTPConnection(target.hostname, target.port, timeout=30)
    connection.request("GET", f"/api/runs/{run}/tokens/stream", headers={"Accept": "text/event-stream"})
    response = connection.getresponse()
    check(response.status == 200)
    seen = 0
    while seen < 3:
        line = response.readline()
        check(line, "the stream ended before its first words")
        seen += line.startswith(b"event: token")
    connection.close()
    view = wait_run(base, run)
    check(view["state"] == "succeeded", view)
    step = next(item for item in view["steps"] if item["node_id"] == "ask")
    check(WHOLE.strip() in json.dumps(step["output"]), step["output"])
    time.sleep(WAIT_SECS + 0.5)
    check(protection(base)["counters"]["streams_stalled"] == before, protection(base)["counters"])
    # The run's text is still there for a reader who comes after.
    events = sse(base, f"/api/runs/{run}/tokens/stream")
    check(named(events, "end") == [{"run_id": run, "state": "succeeded"}], events[-2:])


def chat_and_arena(base):
    session = call(base, "/api/chat/sessions", method="POST", status=201, payload={
        "title": "Phase 173", "mode": "direct_model", "provider_id": "p173-model", "model_id": "stand-in"})
    path = f"/api/chat/sessions/{session['id']}/messages/stream"
    events = sse(base, path, {"content": "say it"})
    order = [name for name, _, _ in events]
    check(order[0] == "start" and order[-1] == "done" and order.count("done") == 1, order[-3:])
    check("".join(item["delta"] for item in named(events, "token")) == WHOLE, order[:5])
    done = named(events, "done")[0]
    check(done["cancelled"] is False and done["assistant"]["content"] == WHOLE and len(done["messages"]) == 2, done)
    # The last event of a reader who read nothing until the answer was stored.
    events = late(base, path, PIECES * PAUSE + 2 * WAIT_SECS, {"content": "say it again"})
    order = [name for name, _, _ in events]
    check(order[-1] == "done" and order.count("done") == 1, order[-3:])
    check("".join(item["delta"] for item in named(events, "token")) == WHOLE, order[:5])
    done = named(events, "done")[0]
    check(done["cancelled"] is False and done["assistant"]["content"] == WHOLE and len(done["messages"]) == 4, done)
    arena = {"prompt": "say it", "candidates": [{"provider_id": "p173-model"}, {"provider_id": "p173-other"}]}
    events = sse(base, "/api/arena/run/stream", arena)
    check([name for name, _, _ in events][-1] == "done", events[-1])
    check([item["status"] for item in named(events, "done")[0]["run"]["results"]] == ["ok", "ok"], events[-1])
    events = late(base, "/api/arena/run/stream", 2 * PIECES * PAUSE + 2 * WAIT_SECS, arena)
    order = [name for name, _, _ in events]
    check(order[-1] == "done" and order.count("done") == 1, order[-3:])
    run = named(events, "done")[0]["run"]
    check([item["status"] for item in run["results"]] == ["ok", "ok"], run)
    check(call(base, f"/api/arena/runs/{run['id']}")["id"] == run["id"])


def main():
    peer = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=peer.serve_forever, daemon=True).start()
    peer_url = f"http://127.0.0.1:{peer.server_address[1]}"
    os.environ["REDDINGTON_STREAM_READER_WAIT_SECS"] = str(WAIT_SECS)
    try:
        with TemporaryDirectory() as folder:
            database = Path(folder) / "p173.sqlite"
            with launch(test_binary(), database) as base:
                provider(base, "p173-model", "stand-in", peer_url)
                provider(base, "p173-other", "stand-in-2", peer_url)
                call(base, "/api/workflows", method="POST", status=201,
                     payload={"workflow": llm_workflow("p173-ask", "p173-model"), "expected_revision": None})
                check(protection(base)["limits"]["stream_reader_wait_secs"] == WAIT_SECS, protection(base)["limits"])
                the_canvas_stream(base)
                one_who_hangs_up(base)
                chat_and_arena(base)
                # Nobody who read, late or not, was given up on.
                check(protection(base)["counters"]["streams_stalled"] == 0, protection(base)["counters"])
            with sqlite3.connect(database) as connection:
                check(connection.execute("PRAGMA user_version").fetchone()[0] == 73)
    finally:
        peer.shutdown()
    print(json.dumps({"studio_phase173_stream_reader_wait": "passed", "checks": CHECKS}))


if __name__ == "__main__":
    sys.exit(main())
