"""A response kept as a file of the File Vault, through the real server.

An HTTP node with `response_file` does not read the response into the step's
output: the body becomes a file of the workflow's own workspace and the step
hands on its id. Checked here against a local server that sends files: the
bytes that are stored, the name and type, what is refused, that nothing of
the content is written to the run, and that no temporary file is left.
"""
import glob
import hashlib
import json
import os
import sys
import threading
from http.server import ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase25_api_smoke import call
from studio_phase154_http_form_body_smoke import RECEIVED, Receiver, run, save, step, upload

OTHER = "p155-other"
MARK = b"P155-ONLY-IN-THE-DOWNLOAD"
PDF = b"%PDF-1.4\n" + bytes(range(256)) * 40 + b"\n" + MARK + b"\n%%EOF\n"
PNG = b"\x89PNG\r\n\x1a\n" + bytes(700)
LIMIT = 10 * 1024 * 1024
ASKED = []
# Where the server under test puts its temporary files; set before it starts.
SCRATCH = {"folder": None}


def held():
    """The temporary files of responses being kept, with their modes."""
    found = []
    for folder in glob.glob(os.path.join(SCRATCH["folder"], "reddington-http-*")):
        body = os.path.join(folder, "body")
        found.append((os.stat(folder).st_mode & 0o777, os.stat(body).st_mode & 0o777, os.path.getsize(body)))
    return found


class Files(Receiver):
    """Sends files on GET; takes uploads on POST as the Phase 154 receiver does."""

    def answer(self, status, body, headers):
        self.send_response(status)
        for name, value in headers.items():
            self.send_header(name, value)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        path = self.path.split("?")[0]
        # What the server holds while it waits for this answer.
        ASKED.append({"path": self.path, "authorization": self.headers.get("Authorization"), "held": held()})
        if path == "/report":
            self.answer(200, PDF, {"Content-Type": "application/pdf; charset=binary",
                                   "Content-Disposition": 'attachment; filename="monthly report.pdf"'})
        elif path == "/img/pixel.png":
            self.answer(200, PNG, {"Content-Type": "image/png"})
        elif path == "/moved":
            self.answer(302, b"", {"Location": "/img/pixel.png"})
        elif path == "/named-badly":
            self.answer(200, b"named badly", {"Content-Type": "text/plain",
                                              "Content-Disposition": 'attachment; filename="../../etc/pass wd;rm.txt"'})
        elif path == "/":
            self.answer(200, b"no name at all", {"Content-Type": "weird type/that is not one"})
        elif path == "/exact":
            self.answer(200, bytes(LIMIT), {"Content-Type": "application/octet-stream"})
        elif path == "/too-big":
            self.answer(200, bytes(LIMIT + 1), {"Content-Type": "application/octet-stream"})
        elif path == "/empty":
            self.answer(200, b"", {"Content-Type": "application/octet-stream"})
        elif path == "/missing":
            self.answer(404, b'{"error":"no such report"}', {"Content-Type": "application/json"})
        else:
            self.answer(500, b"unexpected", {})


def fetcher(workflow_id, url, http=None, then=None):
    nodes = [
        {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
        {"id": "send", "kind": "http", "retry": {"max_retries": 0, "backoff_ms": 10},
         "http": {"method": "GET", "url": url, "allow_private_hosts": True, "timeout_ms": 30000,
                  "response_file": {}, **(http or {})}},
    ]
    edges = [{"from": "start", "from_port": "main", "to": "send", "to_port": "main"}]
    if then:
        nodes.append({"id": "next", **then})
        edges.append({"from": "send", "from_port": "main", "to": "next", "to_port": "main"})
    return {"schema_version": 26, "id": workflow_id, "name": workflow_id, "permission_mode": "full_access",
            "nodes": nodes, "edges": edges}


def files(base, workspace=None):
    listed = call(base, "/api/files" + (f"?workspace_id={workspace}" if workspace else ""))
    return listed["files"] if isinstance(listed, dict) else listed


def raw(base, file_id, workspace=None):
    data, _ = call(base, f"/api/files/{file_id}/raw" + (f"?workspace_id={workspace}" if workspace else ""),
                   raw=True, timeout=60)
    return data


def kept_as_a_file(base, address):
    save(base, fetcher("p155-report", f"{address}/report"))
    view = run(base, "p155-report", {"note": "kept"})
    assert view["state"] == "succeeded", view
    out = step(view)["output"]
    file = out["file"]
    # The name and type the other side gave; the size and hash of what it sent.
    assert file["filename"] == "monthly report.pdf" and file["mime_type"] == "application/pdf", file
    assert file["size_bytes"] == len(PDF) and file["sha256"] == hashlib.sha256(PDF).hexdigest(), file
    assert out["file_id"] == file["file_id"] and out["status"] == 200 and out["ok"] is True, out
    assert out["body_json_or_text"] is None and out["note"] == "kept", out
    assert sorted(file) == ["file_id", "filename", "kind", "mime_type", "sha256", "size_bytes"], file
    # The file is in the vault, byte for byte.
    assert raw(base, file["file_id"]) == PDF
    assert [item["id"] for item in files(base)] == [file["file_id"]], files(base)
    # Nothing of the content is in the run.
    events = call(base, f"/api/runs/{view['id']}/events")
    assert MARK.decode() not in json.dumps([view, events]), "the download reached the run"
    # While the request was out, one empty file only this user can read was waiting for the body;
    # it is gone now that the step has ended.
    assert ASKED[-1]["held"] == [(0o700, 0o600, 0)], ASKED[-1]
    assert held() == [], held()
    return file["file_id"]


def its_name(base, address):
    # From the end of the address, also after a redirect.
    for workflow_id, path in (("p155-pixel", "/img/pixel.png?size=1"), ("p155-moved", "/moved")):
        save(base, fetcher(workflow_id, address + path))
        view = run(base, workflow_id, {})
        assert view["state"] == "succeeded", view
        file = step(view)["output"]["file"]
        assert (file["filename"], file["mime_type"], file["kind"]) == ("pixel.png", "image/png", "image"), file
        assert raw(base, file["file_id"]) == PNG
    # A name the other side gives is only ever a file name.
    save(base, fetcher("p155-badly", f"{address}/named-badly"))
    file = step(run(base, "p155-badly", {}))["output"]["file"]
    assert file["filename"] == "pass wd_rm.txt" and file["mime_type"] == "text/plain", file
    # No name anywhere, and a type that is not one.
    save(base, fetcher("p155-bare", f"{address}/"))
    file = step(run(base, "p155-bare", {}))["output"]["file"]
    assert file["filename"] == "response" and file["mime_type"] == "application/octet-stream", file
    # The node's own name, with a field of the input.
    save(base, fetcher("p155-named", f"{address}/report", {"response_file": {"filename": "report-{{input.id}}.pdf"}}))
    file = step(run(base, "p155-named", {"id": 42}))["output"]["file"]
    assert file["filename"] == "report-42.pdf" and file["mime_type"] == "application/pdf", file
    # A field that is no file name fails the step, and nothing is kept.
    before = len(files(base))
    for bad in ("../../etc/passwd", "a/../b"):
        view = run(base, "p155-named", {"id": bad})
        assert view["state"] == "dead_letter", view
        assert step(view)["failure"].startswith("invalid_output: response_file: ") and "is not a file name" in step(view)["failure"], step(view)
    assert len(files(base)) == before


def what_is_not_kept(base, address):
    before = len(files(base))
    # A response that is not a success is read as any other.
    save(base, fetcher("p155-missing", f"{address}/missing"))
    view = run(base, "p155-missing", {})
    out = step(view)["output"]
    assert view["state"] == "succeeded" and out["status"] == 404 and out["ok"] is False, view
    assert out["body_json_or_text"] == {"error": "no such report"} and "file" not in out and "file_id" not in out, out
    # Larger than a file may be, and empty.
    save(base, fetcher("p155-big", f"{address}/too-big"))
    view = run(base, "p155-big", {})
    assert view["state"] == "dead_letter", view
    assert step(view)["failure"] == ("invalid_output: response_file: the response is larger than the 10 MiB "
                                     "a File Vault file may be"), step(view)
    save(base, fetcher("p155-empty", f"{address}/empty"))
    view = run(base, "p155-empty", {})
    assert view["state"] == "dead_letter" and step(view)["failure"] == "invalid_output: response_file: the response has no body", view
    assert len(files(base)) == before
    # A step that failed leaves no temporary file either; a node that keeps nothing never made one.
    assert [len(item["held"]) for item in ASKED[-3:]] == [1, 1, 1] and held() == [], ASKED[-3:]
    # Exactly the limit is kept.
    save(base, fetcher("p155-exact", f"{address}/exact"))
    view = run(base, "p155-exact", {})
    assert view["state"] == "succeeded", view
    file = step(view)["output"]["file"]
    assert file["size_bytes"] == LIMIT and file["filename"] == "exact", file
    call(base, f"/api/files/{file['file_id']}", method="DELETE", status=204)


def refused_when_saved(base, address):
    cases = [
        ({"response_file": {}, "pagination": {"mode": "page_number", "param": "page"}}, "page after page"),
        ({"response_file": {"filename": "a\nb"}}, "one line"),
        ({"response_file": {"filename": "x" * 181}}, "180 characters"),
        ({"response_file": {"filename": "sk-" + "p6Q7" * 6}}, "one line"),
    ]
    for http, word in cases:
        refused = save(base, fetcher("p155-bad", f"{address}/report", http), status=400)
        assert word in refused["message"], (http, refused)
    data, _ = call(base, "/api/workflows", method="POST", status={400, 422}, raw=True, payload={
        "workflow": fetcher("p155-bad", f"{address}/report", {"response_file": {"path": "/tmp/x"}}),
        "expected_revision": None})
    assert b"path" in data, data
    # A node without the field answers as before.
    old = fetcher("p155-old", f"{address}/missing")
    del old["nodes"][1]["http"]["response_file"]
    save(base, old)
    stored = call(base, "/api/workflows/p155-old")
    stored = stored.get("workflow", stored)
    assert "response_file" not in next(node for node in stored["nodes"] if node["id"] == "send")["http"]
    view = run(base, "p155-old", {})
    assert view["state"] == "succeeded" and "file" not in step(view)["output"] and ASKED[-1]["held"] == [], ASKED[-1]


def in_its_own_workspace(base, address):
    call(base, "/api/workspaces", method="POST", status=201, payload={"id": OTHER, "name": "Other"})
    before = len(files(base))
    save(base, fetcher("p155-theirs", f"{address}/report"), workspace=OTHER)
    view = run(base, "p155-theirs", {})
    assert view["state"] == "succeeded", view
    file_id = step(view)["output"]["file_id"]
    assert [item["id"] for item in files(base, OTHER)] == [file_id] and len(files(base)) == before
    call(base, f"/api/files/{file_id}", status=404)
    assert raw(base, file_id, OTHER) == PDF
    # A full vault fails the step with the reason; the vault takes 256 files.
    for n in range(255):
        upload(base, f"f{n}.txt", b"x", "text/plain", workspace=OTHER)
    view = run(base, "p155-theirs", {})
    assert view["state"] == "dead_letter", view
    assert step(view)["failure"] == "invalid_output: response_file: workspace file vault is full", step(view)
    assert len(files(base, OTHER)) == 256


def handed_on(base, address):
    """What was downloaded is sent on by the next step, by the id the first hands it."""
    save(base, fetcher("p155-chain", f"{address}/report", then={
        "kind": "http", "retry": {"max_retries": 0, "backoff_ms": 10},
        "http": {"method": "POST", "url": f"{address}/p155-chain", "allow_private_hosts": True, "timeout_ms": 30000,
                 "body_multipart": [{"name": "copy", "file_id": "{{input.file_id}}"}]}}))
    view = run(base, "p155-chain", {})
    assert view["state"] == "succeeded", view
    [got] = [item for item in RECEIVED if item["path"] == "/p155-chain"]
    [part] = got["parts"]
    assert (part["name"], part["filename"], part["type"], part["content"]) == ("copy", "monthly report.pdf", "application/pdf", PDF)


def with_a_credential(base, address):
    token = os.environ["P155_TOKEN"]
    save(base, fetcher("p155-auth", f"{address}/report", {"auth_env_var": "P155_TOKEN"}))
    view = run(base, "p155-auth", {})
    assert view["state"] == "succeeded", view
    assert ASKED[-1]["authorization"] == f"Bearer {token}"
    assert token not in json.dumps([view, files(base)])


def main():
    receiver = ThreadingHTTPServer(("127.0.0.1", 0), Files)
    threading.Thread(target=receiver.serve_forever, daemon=True).start()
    address = f"http://127.0.0.1:{receiver.server_port}"
    os.environ["P155_TOKEN"] = "p155-bearer-" + "y8" * 12
    report = {}
    try:
        with TemporaryDirectory() as tmp, TemporaryDirectory() as scratch:
            # The server's temporary files go to a folder of this test, so what it leaves can be counted.
            os.environ["TMPDIR"] = scratch
            SCRATCH["folder"] = scratch
            with launch(test_binary(), Path(tmp) / "kept.sqlite") as base:
                kept_as_a_file(base, address)
                its_name(base, address)
                what_is_not_kept(base, address)
                refused_when_saved(base, address)
                handed_on(base, address)
                with_a_credential(base, address)
                in_its_own_workspace(base, address)
                report["files_kept"] = len(files(base)) + 1
                assert held() == [], f"temporary files were left: {held()}"
    finally:
        os.environ.pop("P155_TOKEN", None)
        os.environ.pop("TMPDIR", None)
        receiver.shutdown()
    report["requests_answered"] = len(ASKED)
    print(json.dumps({"studio_phase155_http_response_file": "passed", **report}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
