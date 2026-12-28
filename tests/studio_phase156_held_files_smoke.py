"""Files the server stores for a run are held until the run has them, and stored nowhere else.

What a call brings to a webhook, and a response an HTTP step keeps, go into the
File Vault before the run or the step that will hold them is settled. Checked
here, against a local server only:

* a JSON body cannot name a file on a webhook that takes files;
* a webhook that changed while a body was on its way is not handed the call,
  and nothing of the call is stored in any workspace;
* only so many bodies with files are held in memory at once;
* a response whose workflow changed workspace, or whose run was cancelled,
  while the request was out is not stored; a name that is no file name stops
  the request before it leaves;
* what a server that stopped leaves behind is settled when it starts again.

The last is not a server killed at a chosen instant, which no test can time:
the rows a stop would leave are written into the database while the server is
down. A workflow in another workspace "by now" is written the same way, as a
second process would leave it.
"""
import http.client
import json
import os
import socket
import sqlite3
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import urlparse

from server_harness import launch, test_binary
from studio_phase25_api_smoke import call
from studio_phase60_stop_and_respond_smoke import chain, step, wait_run
from studio_phase153_webhook_test_call_smoke import send
from studio_phase155_http_response_file_smoke import fetcher, files
from studio_phase156_webhook_files_smoke import BLOB, LIVE, SECRET, SIGNED, form, post_form, started

OTHER = "p156h-other"
GHOST = "p156h-ghost"
GRACE_MS = 10 * 60 * 1000
PDF = b"%PDF-1.7\n" + bytes(range(256)) * 8
ARRIVED = {}
RELEASE = {}


class Gate(BaseHTTPRequestHandler):
    """Answers a GET only when the test lets it: the request is out for as long as the test says."""

    def do_GET(self):
        ARRIVED.setdefault(self.path, threading.Event()).set()
        RELEASE.setdefault(self.path, threading.Event()).wait(30)
        try:
            self.send_response(200)
            self.send_header("Content-Type", "application/pdf")
            self.send_header("Content-Length", str(len(PDF)))
            self.end_headers()
            self.wfile.write(PDF)
        except OSError:
            # The other side hung up: a cancelled run does that.
            pass

    def log_message(self, *args):
        pass


def gate(path):
    ARRIVED[path], RELEASE[path] = threading.Event(), threading.Event()
    return ARRIVED[path], RELEASE[path]


def until(check, what, timeout=20):
    deadline = time.time() + timeout
    while time.time() < deadline:
        if check():
            return
        time.sleep(0.02)
    raise AssertionError(what)


def held(base):
    return call(base, "/api/system/health")["protection"]["held_files"]


def rows(db, sql, *values):
    with sqlite3.connect(db, timeout=20) as connection:
        return connection.execute(sql, values).fetchall()


def write(db, sql, *values):
    with sqlite3.connect(db, timeout=20) as connection:
        connection.execute(sql, values)


def vault(db):
    """Every file of every workspace, as its row says and as the disk does."""
    stored = rows(db, "SELECT workspace_id, id FROM workspace_files ORDER BY id")
    root = Path(db).parent / "workspace-files"
    on_disk = sorted(f"{item.parent.name}/{item.name}" for item in root.glob("*/*")) if root.is_dir() else []
    assert on_disk == sorted(f"{workspace}/{file_id}" for workspace, file_id in stored), (stored, on_disk)
    return stored


def runs_of(db, workflow_id):
    return rows(db, "SELECT COUNT(*) FROM runs WHERE workflow_id=?", workflow_id)[0][0]


def hook(base, name, options, revision=None, secret="P156_SECRET"):
    trigger = {"trigger_type": "webhook", "path": f"p156h-{name}", "method": "POST", "options": options}
    if secret:
        trigger["secret_env"] = secret
    workflow = chain(f"p156h-{name}", [{"id": "keep", "kind": "set", "fields": {"kept": True}}], schema=30, trigger=trigger)
    call(base, "/api/workflows", method="POST", status=201, payload={"workflow": workflow, "expected_revision": revision})
    synced = call(base, "/api/triggers/sync", method="POST", payload={"workflow_id": workflow["id"], "workflow": workflow})
    return synced["triggers"][0]


class Slow:
    """A call whose body arrives in two halves, the second when the test says."""

    def __init__(self, base, path, body, kind, headers=SIGNED):
        target = urlparse(base)
        head = "".join(f"{name}: {value}\r\n" for name, value in {
            "Host": f"{target.hostname}:{target.port}", "Content-Type": kind,
            "Content-Length": str(len(body)), "Connection": "close", **headers}.items())
        half = len(body) // 2
        self.rest = body[half:]
        self.connection = socket.create_connection((target.hostname, target.port), timeout=40)
        self.connection.sendall(f"POST {path} HTTP/1.1\r\n{head}\r\n".encode() + body[:half])

    def finish(self):
        try:
            self.connection.sendall(self.rest)
            response = http.client.HTTPResponse(self.connection)
            response.begin()
            data = response.read()
            return response.status, json.loads(data), dict(response.getheaders())
        finally:
            self.connection.close()


def a_json_body_names_no_file(base, db):
    """The keys the server writes are its own in a JSON body too."""
    mine = call(base, "/api/files/upload", method="POST", payload={
        "filename": "mine.txt", "mime_type": "text/plain", "content_base64": "bWluZQ=="})["file"]["id"]
    sent = {"file_id": mine, "attachments": [{"file_id": mine}], "note": "kept"}
    hook(base, "json", {"files": True})
    out = started(base, send(base, LIVE + "p156h-json", payload=sent, headers=SIGNED))
    assert out["note"] == "kept" and "file_id" not in out and "attachments" not in out, out
    # Not at the top, not under `input`, not in the body as the webhook saw it.
    assert mine not in json.dumps(out), out
    # A form field of one of those names fares no better (as before).
    out = started(base, post_form(base, LIVE + "p156h-json", [("file_id", None, None, mine.encode()), ("note", None, None, b"kept")]))
    assert out["note"] == "kept" and mine not in json.dumps(out), out
    # A webhook without the option reads its body as it always did.
    hook(base, "json-plain", {})
    out = started(base, send(base, LIVE + "p156h-json-plain", payload=sent, headers=SIGNED))
    assert out["file_id"] == mine and out["note"] == "kept", out
    return 3


def changed_while_the_body_was_on_its_way(base, db):
    """The webhook is checked again once the body is in, before anything is stored or handed on."""
    path = LIVE + "p156h-swap"
    body, kind = form([("title", None, None, b"slow"), ("scan", "s.bin", None, BLOB)])
    options = {"files": True}
    hook(base, "swap", options)

    def slowly(change=None):
        call_ = Slow(base, path, body, kind)
        # The caller is let in and the server waits for the rest of the body.
        until(lambda: held(base)["webhook_calls_in_memory"] == 1, "the call was not taken in")
        if change:
            change()
        answer = call_.finish()
        until(lambda: held(base)["webhook_calls_in_memory"] == 0, "the body was not let go")
        return answer

    # Nothing changes: a slow body is stored and handed on as any other.
    status, answer, _ = slowly()
    assert status == 200 and answer["ok"] is True, (status, answer)
    assert step(wait_run(base, answer["run_id"]), "start")["output"]["title"] == "slow"
    before, ran = vault(db), runs_of(db, "p156h-swap")
    assert len(before) >= 2

    def unchanged():
        assert vault(db) == before and runs_of(db, "p156h-swap") == ran, (vault(db), before)
        assert held(base) == {"waiting_for_a_run": 0, "webhook_calls_in_memory": 0}, held(base)

    def refused(change):
        status, answer, _ = slowly(change)
        assert status == 409 and answer["error"] == "changed", (status, answer)
        unchanged()

    # Its options change while the body is on its way.
    refused(lambda: hook(base, "swap", {"files": True, "allowed_ips": ["127.0.0.1"]}, revision=1))
    # It asks for another secret.
    os.environ["P156H_NEW_SECRET"] = SECRET
    refused(lambda: hook(base, "swap", options, revision=2, secret="P156H_NEW_SECRET"))
    hook(base, "swap", options, revision=3)
    # Its workflow is in another workspace by now.
    call(base, "/api/workspaces", method="POST", status=201, payload={"id": OTHER, "name": "Other"})

    def moved(workspace):
        return lambda: write(db, "UPDATE workflows SET workspace_id=? WHERE id='p156h-swap'", workspace)

    refused(moved(OTHER))
    assert files(base, OTHER) == []
    # The address is another webhook's by now: the first is gone and a second took its path.
    moved("default")()

    def replaced():
        write(db, "UPDATE trigger_registrations SET id=id || '-b' WHERE webhook_path='p156h-swap'")

    refused(replaced)
    write(db, "UPDATE trigger_registrations SET id=substr(id, 1, length(id) - 2) WHERE webhook_path='p156h-swap'")
    # Back as it was, the same call is taken again.
    status, answer, _ = slowly()
    assert status == 200 and answer["ok"] is True, (status, answer)
    wait_run(base, answer["run_id"])
    before, ran = vault(db), runs_of(db, "p156h-swap")

    # A workspace that cannot be read: nothing is stored, the default workspace included.
    moved(GHOST)()
    status, answer, _ = post_form(base, path, [("scan", "g.bin", None, b"private")])
    assert status == 404, (status, answer)
    unchanged()
    moved("default")()
    return 6


def only_so_many_at_once(base, db):
    """Two calls with files are being read; a third is told to come back, unread."""
    path = LIVE + "p156h-busy"
    hook(base, "busy", {"files": True})
    body, kind = form([("scan", "b.bin", None, BLOB)])
    first, second = Slow(base, path, body, kind), Slow(base, path, body, kind)
    until(lambda: held(base)["webhook_calls_in_memory"] == 2, "two calls were not taken in")
    before = vault(db)
    status, answer, headers = post_form(base, path, [("scan", "c.bin", None, b"third")])
    assert status == 429 and answer["error"] == "busy", (status, answer)
    assert {name.lower(): value for name, value in dict(headers).items()}["retry-after"] == "1", headers
    # Someone who would not be let in is told that, and takes no room.
    status, answer, _ = post_form(base, path, [("scan", "c.bin", None, b"third")], headers={})
    assert status == 401, (status, answer)
    assert held(base)["webhook_calls_in_memory"] == 2 and vault(db) == before
    # A webhook that takes no files is not held up.
    hook(base, "busy-plain", {})
    assert send(base, LIVE + "p156h-busy-plain", payload={"n": 1}, headers=SIGNED)[0] == 200
    for call_ in (first, second):
        status, answer, _ = call_.finish()
        assert status == 200 and answer["ok"] is True, (status, answer)
        wait_run(base, answer["run_id"])
    until(lambda: held(base)["webhook_calls_in_memory"] == 0, "the bodies were not let go")
    status, answer, _ = post_form(base, path, [("scan", "c.bin", None, b"third")])
    assert status == 200 and answer["ok"] is True, (status, answer)
    wait_run(base, answer["run_id"])
    assert len(vault(db)) == len(before) + 3 and held(base)["waiting_for_a_run"] == 0
    return 5


def start(base, workflow_id, payload):
    return call(base, "/api/runs", method="POST", status=202, payload={"workflow_id": workflow_id, "input": payload})["run_id"]


def a_response_and_the_step_that_keeps_it(base, db, address):
    """A response is stored only for a step that is still to be settled, in the workspace it was asked from."""
    def save(workflow):
        call(base, "/api/workflows", method="POST", status=201, payload={"workflow": workflow, "expected_revision": None})

    # Kept: the step holds the file and no receipt is left.
    arrived, release = gate("/kept")
    release.set()
    save(fetcher("p156h-kept", f"{address}/kept"))
    view = wait_run(base, start(base, "p156h-kept", {}))
    assert view["state"] == "succeeded", view
    kept = step(view, "send")["output"]["file_id"]
    before = vault(db)
    assert ("default", kept) in before and held(base)["waiting_for_a_run"] == 0

    def nothing_new():
        assert vault(db) == before, (vault(db), before)
        assert held(base)["waiting_for_a_run"] == 0, held(base)

    # The workflow is in another workspace when the answer comes.
    arrived, release = gate("/moved")
    save(fetcher("p156h-moved", f"{address}/moved"))
    run_id = start(base, "p156h-moved", {})
    assert arrived.wait(20), "the request did not leave"
    write(db, "UPDATE workflows SET workspace_id=? WHERE id='p156h-moved'", OTHER)
    release.set()
    view = wait_run(base, run_id)
    assert view["state"] == "dead_letter", view
    reason = "invalid_output: response_file: the workflow changed workspace while the request was out"
    assert step(view, "send")["failure"] == reason, step(view, "send")
    nothing_new()

    # The run is cancelled while the request is out.
    arrived, release = gate("/cancelled")
    save(fetcher("p156h-cancelled", f"{address}/cancelled"))
    run_id = start(base, "p156h-cancelled", {})
    assert arrived.wait(20), "the request did not leave"
    call(base, f"/api/runs/{run_id}/cancel", method="POST", payload={})
    release.set()
    assert wait_run(base, run_id)["state"] == "cancelled"
    time.sleep(1.0)
    nothing_new()

    # A name that is no file name: the request never leaves.
    arrived, release = gate("/named")
    release.set()
    save(fetcher("p156h-named", f"{address}/named", {"response_file": {"filename": "{{input.name}}"}}))
    view = wait_run(base, start(base, "p156h-named", {"name": "../../etc/passwd"}))
    assert view["state"] == "dead_letter", view
    failure = step(view, "send")["failure"]
    assert failure.startswith("invalid_output: response_file: ") and failure.endswith("is not a file name"), failure
    assert not arrived.is_set(), "the request left before its file name was checked"
    nothing_new()
    view = wait_run(base, start(base, "p156h-named", {"name": "report.pdf"}))
    assert view["state"] == "succeeded" and step(view, "send")["output"]["file"]["filename"] == "report.pdf", view
    return 5


def what_a_stop_leaves(base, db):
    """Before the stop: a file its run took, a file no run took, and one stored a moment ago."""
    path = LIVE + "p156h-stop"
    hook(base, "stop", {"files": True})
    status, answer, _ = post_form(base, path, [("scan", "taken.bin", None, b"taken by its run")])
    assert status == 200, (status, answer)
    taken = step(wait_run(base, answer["run_id"]), "start")["output"]["file_id"]

    def upload(name):
        return call(base, "/api/files/upload", method="POST", payload={
            "filename": name, "mime_type": "text/plain", "content_base64": "eA=="})["file"]["id"]

    return {"taken": taken, "orphan": upload("orphan.txt"), "fresh": upload("fresh.txt"), "plain": upload("plain.txt")}


def leave_receipts(db, left):
    """Writes the receipts a server leaves when it stops before a run takes its files, or lets them go."""
    now = int(time.time() * 1000)
    long_ago = now - GRACE_MS - 60_000
    for file_id, at in ((left["taken"], long_ago), (left["orphan"], long_ago), (left["fresh"], now)):
        write(db, "INSERT INTO file_receipts(file_id,workspace_id,origin,workflow_id,run_id,node_id,created_at) "
                  "VALUES (?,'default','webhook','p156h-stop',NULL,NULL,?)", file_id, at)


def settled_at_the_next_start(base, db, left):
    until(lambda: rows(db, "SELECT COUNT(*) FROM file_receipts")[0][0] == 1, "the receipts were not settled at start")
    mine = {file_id for workspace, file_id in vault(db) if workspace == "default"}
    # Its run names it: the file stays. No run names it: the file goes, row and bytes.
    assert left["taken"] in mine and left["orphan"] not in mine, (left, mine)
    # Within the grace time nothing is decided; a file with no receipt is nobody's to settle.
    assert left["fresh"] in mine and left["plain"] in mine, (left, mine)
    assert rows(db, "SELECT file_id FROM file_receipts") == [(left["fresh"],)]
    assert held(base)["waiting_for_a_run"] == 1
    call(base, f"/api/files/{left['orphan']}", status=404)
    return 4


def main():
    receiver = ThreadingHTTPServer(("127.0.0.1", 0), Gate)
    threading.Thread(target=receiver.serve_forever, daemon=True).start()
    address = f"http://127.0.0.1:{receiver.server_port}"
    saved = {name: os.environ.get(name) for name in ("P156_SECRET", "REDDINGTON_WEBHOOK_FILES_AT_ONCE", "P156H_NEW_SECRET")}
    os.environ["P156_SECRET"] = SECRET
    os.environ["REDDINGTON_WEBHOOK_FILES_AT_ONCE"] = "2"
    report = {}
    try:
        with TemporaryDirectory() as tmp:
            db = str(Path(tmp) / "held.sqlite")
            with launch(test_binary(), db) as base:
                assert call(base, "/api/system/health")["protection"]["limits"]["webhook_files_at_once"] == 2
                report["a_json_body_names_no_file"] = a_json_body_names_no_file(base, db)
                report["changed_while_the_body_was_on_its_way"] = changed_while_the_body_was_on_its_way(base, db)
                report["only_so_many_at_once"] = only_so_many_at_once(base, db)
                report["a_response_and_the_step_that_keeps_it"] = a_response_and_the_step_that_keeps_it(base, db, address)
                left = what_a_stop_leaves(base, db)
            leave_receipts(db, left)
            with launch(test_binary(), db) as base:
                report["settled_at_the_next_start"] = settled_at_the_next_start(base, db, left)
            # A limit that is not a number in its range stops the server from starting.
            os.environ["REDDINGTON_WEBHOOK_FILES_AT_ONCE"] = "0"
            try:
                with launch(test_binary(), db):
                    raise AssertionError("the server started with a limit of 0")
            except (AssertionError, TimeoutError) as error:
                assert "limit of 0" not in str(error), error
            report["a_limit_out_of_range_is_refused"] = 1
    finally:
        for name, value in saved.items():
            if value is None:
                os.environ.pop(name, None)
            else:
                os.environ[name] = value
        receiver.shutdown()
    print(json.dumps({"studio_phase156_held_files": "passed", **report}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
