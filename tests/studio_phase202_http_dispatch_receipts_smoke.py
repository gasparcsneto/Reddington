"""Qualify outbound workflow receipts with a loopback HTTP peer and a real worker."""
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import select
import signal
import socket
import sqlite3
from tempfile import TemporaryDirectory
import threading
import time
from urllib.parse import parse_qs, urlsplit

from server_harness import launch, test_binary
from studio_phase201_mcp_effect_receipt_smoke import expire_lease, run_ends
from studio_phase52_run_ceilings_smoke import call, chain, save


@contextmanager
def lab(*, padding=0, peer_closed=None, response_delay_by_page=None, hold_page=None):
    dispatched = {}
    held = threading.Event()
    release = threading.Event()

    class Peer(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def dispatch(self):
            self.rfile.read(int(self.headers.get("Content-Length", "0")))
            url = urlsplit(self.path)
            page = int(parse_qs(url.query).get("page", ["1"])[0])
            seen = dispatched.setdefault(url.path, [])
            seen.append(page)
            if url.path == "/interrupted" and (hold_page is None or page == hold_page):
                held.set()
                if peer_closed is None:
                    release.wait(20)
                else:
                    deadline = time.monotonic() + 20
                    while not release.is_set() and time.monotonic() < deadline:
                        if not select.select([self.connection], [], [], 0.05)[0]:
                            continue
                        try:
                            disconnected = not self.connection.recv(1, socket.MSG_PEEK)
                        except ConnectionResetError:
                            disconnected = True
                        if disconnected:
                            peer_closed.set()
                            return
            elif url.path not in {"/interrupted", "/file"} and len(seen) == (
                2 if url.path in {"/paged", "/get"} else 1
            ):
                self.connection.shutdown(socket.SHUT_RDWR)
                return
            if response_delay_by_page and page in response_delay_by_page:
                time.sleep(response_delay_by_page[page])
            result = {"data": [{"page": page}]}
            if padding:
                result["padding"] = "z" * padding
            response = json.dumps(result).encode()
            try:
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(response)))
                self.end_headers()
                self.wfile.write(response)
            except (BrokenPipeError, ConnectionResetError):
                pass

        do_GET = do_POST = do_PUT = do_PATCH = do_DELETE = dispatch

    with ThreadingHTTPServer(("127.0.0.1", 0), Peer) as peer:
        thread = threading.Thread(target=peer.serve_forever, daemon=True)
        thread.start()
        try:
            yield f"http://127.0.0.1:{peer.server_port}", dispatched, held, release
        finally:
            release.set()
            peer.shutdown()
            thread.join()


def start(base, peer, name, method="POST", paged=False, keep=False):
    settings = {"method": method, "url": f"{peer}/{name}", "timeout_ms": 2500,
                "allow_private_hosts": True}
    if paged:
        settings["pagination"] = {"mode": "page_number", "param": "page", "max_pages": 2,
                                  "items_path": "data"}
    if keep:
        settings["response_file"] = {"filename": "fixture.json"}
    workflow = chain(name, [{"id": "worker", "kind": "http", "http": settings,
                             "on_error": "continue", "retry": {"max_retries": 1, "backoff_ms": 10}}])
    save(base, workflow)
    return call(base, "/api/runs", method="POST", status=202,
                payload={"workflow_id": name, "input": {}})["run_id"]


def receipts(database, run):
    with sqlite3.connect(database) as sqlite:
        return sqlite.execute(
            """SELECT operation_id, position, connector_ref, tool_ref, state FROM workflow_dispatch_receipts
               WHERE run_id=? ORDER BY position""", (run,)
        ).fetchall()


def refuse_unconfirmed(base, database, run, states, method="POST"):
    view = run_ends(base, run)
    rows = receipts(database, run)
    assert [row[1:] for row in rows] == [(n, None, method, state)
                                          for n, state in enumerate(states, 1)], rows
    failed = next(step for step in view["steps"] if step["node_id"] == "worker")
    assert view["state"] == "dead_letter" and "operator reconciliation required" in failed["failure"], view
    assert failed["failure"].endswith(rows[-1][0]), failed


def exercise(database):
    with lab() as (peer, dispatched, held, release):
        with launch(test_binary(), database, include_pid=True) as (base, pid):
            for method in ("POST", "PUT", "PATCH", "DELETE"):
                name = method.lower()
                run = start(base, peer, name, method=method)
                refuse_unconfirmed(base, database, run, ["indeterminate"], method)
                assert dispatched[f"/{name}"] == [1], dispatched
            run = start(base, peer, "paged", paged=True)
            refuse_unconfirmed(base, database, run, ["acknowledged", "indeterminate"])
            assert dispatched["/paged"] == [1, 2], dispatched
            run = start(base, peer, "get", method="GET", paged=True)
            assert run_ends(base, run)["state"] == "succeeded"
            assert dispatched["/get"] == [1, 2, 1, 2] and receipts(database, run) == [], dispatched
            run = start(base, peer, "file", keep=True)
            view = run_ends(base, run)
            assert view["state"] == "succeeded" and dispatched["/file"] == [1], view
            step = next(item for item in view["steps"] if item["node_id"] == "worker")
            assert step["output"].get("file_id") and receipts(database, run)[0][-1] == "acknowledged", view
            interrupted = start(base, peer, "interrupted")
            assert held.wait(10), "HTTP peer did not receive the mutating request"
            assert receipts(database, interrupted)[0][-1] == "started"
            os.kill(pid, signal.SIGKILL)
        release.set()
        expire_lease(database, interrupted)
        with launch(test_binary(), database) as base:
            refuse_unconfirmed(base, database, interrupted, ["indeterminate"])
            assert dispatched["/interrupted"] == [1], dispatched
        print(json.dumps({"studio_phase202_http_dispatch_receipts": "passed", "observed_requests": dispatched}))


if __name__ == "__main__":
    with TemporaryDirectory() as folder:
        exercise(Path(folder) / "http-effects.sqlite")
