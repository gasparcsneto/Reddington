"""Files on a webhook, through the real server.

A webhook trigger with `options.files` takes a form with files, or a body
that is one file. The files go into the File Vault of the workflow's own
workspace and the run is handed their ids. Checked here: the bytes that are
stored, what the run is handed, that a caller cannot name a file of the
vault, that nobody's large body is read before they are let in, that a call
which does not become a run leaves no file, and that a webhook without the
option answers as before.
"""
import hashlib
import http.client
import json
import os
import socket
import sys
import threading
from http.server import ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import urlparse

from server_harness import launch, test_binary
from studio_phase25_api_smoke import call
from studio_phase60_stop_and_respond_smoke import chain, publish, save, step, wait_run
from studio_phase153_webhook_test_call_smoke import listen, send, settled
from studio_phase154_http_form_body_smoke import RECEIVED, Receiver
from studio_phase155_http_response_file_smoke import files, raw

SECRET = "p156-webhook-secret-0123456789abcdef"
SIGNED = {"X-Reddington-Secret": SECRET}
LIVE = "/api/webhooks/"
TEST = "/api/webhook-tests/"
OTHER = "p156-other"
MARK = b"P156-ONLY-IN-THE-UPLOAD"
# Every byte value, and lines that look like the end of a form with another
# boundary (a sender picks a boundary that its content does not hold).
BLOB = (bytes(range(256)) + b"\r\n--q156--\r\n--p15\r\n\r\n") * 900 + MARK
MIB = 1024 * 1024


def form(parts, boundary="p156"):
    """A multipart body of `(name, filename or None, type or None, content)` parts."""
    body = b""
    for name, filename, kind, content in parts:
        body += f"--{boundary}\r\n".encode()
        line = f'Content-Disposition: form-data; name="{name}"'
        if filename is not None:
            line += f'; filename="{filename}"'
        body += line.encode() + b"\r\n"
        if kind:
            body += f"Content-Type: {kind}\r\n".encode()
        body += b"\r\n" + content + b"\r\n"
    return body + f"--{boundary}--\r\n".encode(), f"multipart/form-data; boundary={boundary}"


def post_form(base, path, parts, headers=SIGNED, **more):
    body, kind = form(parts)
    return send(base, path, raw=body, headers={"Content-Type": kind, **(headers or {})}, **more)


def hooked(base, name, *, options=None, secret="P156_SECRET", nodes=None, mode=None, workspace=None):
    trigger = {"trigger_type": "webhook", "path": f"p156-{name}", "method": "POST"}
    if secret:
        trigger["secret_env"] = secret
    if options is not None:
        trigger["options"] = options
    if mode:
        trigger["response_mode"] = mode
    workflow = chain(f"p156-{name}", nodes or [{"id": "keep", "kind": "set", "fields": {"kept": True}}],
                     schema=30, trigger=trigger)
    if workspace is None:
        return publish(base, workflow)
    call(base, f"/api/workflows?workspace_id={workspace}", method="POST", status=201,
         payload={"workflow": workflow, "expected_revision": None})
    synced = call(base, "/api/triggers/sync", method="POST", payload={"workflow_id": workflow["id"], "workflow": workflow})
    return synced["triggers"][0]


def answered_unread(base, path, headers, wait):
    """Promises a 3 MiB body, sends 1 KiB of it and waits: the status line, or None if none came.

    A server that reads the body before it decides is still waiting for the rest.
    """
    target = urlparse(base)
    head = "".join(f"{name}: {value}\r\n" for name, value in {
        "Host": f"{target.hostname}:{target.port}", "Content-Type": "application/pdf",
        "Content-Length": str(3 * MIB), **headers}.items())
    with socket.create_connection((target.hostname, target.port), timeout=wait) as connection:
        connection.sendall(f"POST {path} HTTP/1.1\r\n{head}\r\n".encode() + bytes(1024))
        try:
            return connection.recv(4096).split(b"\r\n")[0].decode() or None
        except socket.timeout:
            return None


def started(base, answer):
    status, body, _ = answer
    assert status == 200 and body["ok"] is True, answer
    return step(wait_run(base, body["run_id"]), "start")["output"]


def a_form_with_files(base):
    hooked(base, "inbox", options={"files": True})
    out = started(base, post_form(base, LIVE + "p156-inbox", [
        ("title", None, None, "Fatura de março".encode()),
        ("tag", None, None, b"a"), ("tag", None, None, b"b"),
        ("scan", "C:\\docs\\in voice.pdf", "application/pdf", BLOB),
        ("photo", "../../etc/pass wd.png", "image/png", b"\x89PNG\r\n\x1a\n" + bytes(64)),
        ("unused", "", "application/octet-stream", b""),
    ]))
    # The text fields are the body's fields; the files are in the vault, byte for byte.
    assert out["title"] == "Fatura de março" and out["tag"] == ["a", "b"] and "unused" not in out, out
    scan, photo = out["attachments"]
    assert out["file_id"] == scan["file_id"], out
    assert (scan["field"], scan["filename"], scan["mime_type"], scan["kind"]) == ("scan", "in voice.pdf", "application/pdf", "document"), scan
    assert scan["size_bytes"] == len(BLOB) and scan["sha256"] == hashlib.sha256(BLOB).hexdigest(), scan
    assert (photo["field"], photo["filename"], photo["mime_type"], photo["kind"]) == ("photo", "pass wd.png", "image/png", "image"), photo
    assert raw(base, scan["file_id"]) == BLOB
    assert sorted(item["id"] for item in files(base)) == sorted([scan["file_id"], photo["file_id"]])
    # The same under `webhook.body`, and nothing of a file's content in the run.
    assert out["webhook"]["body"]["attachments"] == out["attachments"], out["webhook"]
    assert MARK.decode() not in json.dumps(out)
    return scan["file_id"]


def a_body_that_is_one_file(base, known):
    pdf = b"%PDF-1.4\n" + bytes(range(256)) * 8
    out = started(base, send(base, LIVE + "p156-inbox?source=scanner", raw=pdf, headers={
        **SIGNED, "Content-Type": "application/pdf", "Content-Disposition": 'attachment; filename="../re port.pdf"'}))
    [only] = out["attachments"]
    assert (only["field"], only["filename"], only["mime_type"]) == ("data", "re port.pdf", "application/pdf"), only
    assert raw(base, only["file_id"]) == pdf and out["file_id"] == only["file_id"]
    assert out["webhook"]["query"] == {"source": "scanner"}, out["webhook"]
    # No name sent: `upload`.
    out = started(base, send(base, LIVE + "p156-inbox", raw=b"\x00\x01\x02", headers={**SIGNED, "Content-Type": "application/octet-stream"}))
    assert out["attachments"][0]["filename"] == "upload", out
    # JSON and text are read as they always were, and a caller cannot name a file of the vault:
    # with files on, `file_id` and `attachments` are the server's to write.
    out = started(base, send(base, LIVE + "p156-inbox", payload={"order": 7}, headers=SIGNED))
    assert out["order"] == 7 and "attachments" not in out, out
    out = started(base, post_form(base, LIVE + "p156-inbox", [
        ("file_id", None, None, known.encode()), ("attachments", None, None, b"[]"), ("note", None, None, b"n")]))
    assert out["note"] == "n" and "file_id" not in out and "attachments" not in out, out
    assert "file_id" not in out["webhook"]["body"], out["webhook"]


def refused_before_anything_is_kept(base):
    before = len(files(base))
    blob_form = [("scan", "a.bin", None, b"x" * 2048)]
    # No secret, a wrong one, a paused trigger: answered as on any webhook.
    assert post_form(base, LIVE + "p156-inbox", blob_form, headers=None)[0] == 401
    assert post_form(base, LIVE + "p156-inbox", blob_form, headers={"X-Reddington-Secret": "wrong"})[0] == 401
    # A caller who is not let in is answered without their body being read:
    # 3 MiB arrives nowhere, and the answer is the refusal, not "too large".
    status, refused, _ = send(base, LIVE + "p156-inbox", raw=bytes(3 * MIB), headers={"Content-Type": "application/pdf"})
    assert status == 401 and refused["error"] == "unauthorized", (status, refused)
    # Seen from the wire: with 1 KiB of a promised 3 MiB sent, a stranger already has the refusal,
    # and a caller who signed in is still being read. The same on a paused trigger.
    assert answered_unread(base, LIVE + "p156-inbox", {}, 20) == "HTTP/1.1 401 Unauthorized"
    assert answered_unread(base, LIVE + "p156-inbox", {"X-Reddington-Secret": "wrong"}, 20) == "HTTP/1.1 401 Unauthorized"
    assert answered_unread(base, LIVE + "p156-inbox", SIGNED, 2) is None
    paused = hooked(base, "paused", options={"files": True})
    assert send(base, f"/api/triggers/{paused['id']}", method="PATCH", payload={"enabled": False})[0] == 200
    assert answered_unread(base, LIVE + "p156-paused", SIGNED, 20) == "HTTP/1.1 409 Conflict"
    status, refused, _ = post_form(base, LIVE + "p156-paused", blob_form)
    assert status == 409 and refused["error"] == "paused", (status, refused)
    # Forms that are not forms, and more than a call may bring.
    for body, kind, word in [
        (b"--p156\r\nContent-Disposition: form-data; name=\"x\"\r\n\r\nnever closed", "multipart/form-data; boundary=p156", "not closed"),
        (b"nothing", "multipart/form-data; boundary=p156", "no parts"),
        (b"--p156--\r\n", "multipart/form-data", "boundary"),
        (form([("f", "a.bin", None, b"")])[0], "multipart/form-data; boundary=p156", "is empty"),
        (form([("f", f"{n}.bin", None, b"x") for n in range(5)])[0], "multipart/form-data; boundary=p156", "up to 4 files"),
        (form([("t", None, None, b"a" * (16 * 1024 + 1))])[0], "multipart/form-data; boundary=p156", "too large"),
        (form([("t", None, None, b"a" * (9 * 1024)), ("u", None, None, b"a" * (8 * 1024))])[0],
         "multipart/form-data; boundary=p156", "too large"),
    ]:
        status, refused, _ = send(base, LIVE + "p156-inbox", raw=body, headers={**SIGNED, "Content-Type": kind})
        assert status == 400 and refused["error"] == "invalid_form" and word in refused["message"], (kind, status, refused)
    # A file larger than a vault file, and a body larger than a call.
    status, refused, _ = post_form(base, LIVE + "p156-inbox", [("f", "big.bin", None, bytes(10 * MIB + 1))])
    assert status == 400 and "larger than 10 MiB" in refused["message"], (status, refused)
    assert send(base, LIVE + "p156-inbox", raw=bytes(12 * MIB + 1), headers={**SIGNED, "Content-Type": "application/pdf"})[0] == 413
    # A method the trigger does not take, and text that does not fit a run's input once it is
    # written as JSON: the call is refused after its files were stored, and they are taken back.
    status, _, _ = post_form(base, LIVE + "p156-inbox", blob_form, method="PUT")
    assert status in (400, 405), status
    status, refused, _ = post_form(base, LIVE + "p156-inbox", [("t", None, None, b'"' * (16 * 1024)), *blob_form])
    assert status == 400 and refused["message"] == "payload exceeds 64 KiB", (status, refused)
    # Text up to the limit of a form fits.
    out = started(base, post_form(base, LIVE + "p156-inbox", [("t", None, None, b"a" * (12 * 1024)), ("u", None, None, b"a" * (4 * 1024)), *blob_form]))
    assert len(out["t"]) == 12 * 1024 and len(out["u"]) == 4 * 1024 and out["input"]["file_id"] == out["file_id"]
    call(base, f"/api/files/{out['file_id']}", method="DELETE", status=204)
    assert len(files(base)) == before, "a refused call left a file"
    # Exactly 10 MiB is kept.
    out = started(base, post_form(base, LIVE + "p156-inbox", [("f", "exact.bin", None, bytes(10 * MIB))]))
    assert out["attachments"][0]["size_bytes"] == 10 * MIB, out
    call(base, f"/api/files/{out['file_id']}", method="DELETE", status=204)


def without_the_option(base):
    """A webhook that does not take files reads its body as before."""
    hooked(base, "plain")
    body, kind = form([("title", None, None, b"t"), ("scan", "a.pdf", "application/pdf", b"%PDF")])
    before = len(files(base))
    out = started(base, send(base, LIVE + "p156-plain", raw=body, headers={**SIGNED, "Content-Type": kind}))
    assert isinstance(out["webhook"]["body"], str) and "attachments" not in out, out
    assert len(files(base)) == before
    # Its bodies are still read up to 64 KiB.
    assert send(base, LIVE + "p156-plain", raw=b"x" * (64 * 1024 + 1), headers=SIGNED)[0] == 413
    assert send(base, LIVE + "p156-plain", payload={"pad": "x" * 20000}, headers=SIGNED)[0] == 200


def refused_when_saved(base):
    def trigger(options, secret="P156_SECRET"):
        binding = {"trigger_type": "webhook", "path": "p156-bad", "method": "POST", "options": options}
        if secret:
            binding["secret_env"] = secret
        return chain("p156-bad", [{"id": "keep", "kind": "set", "fields": {"kept": True}}], schema=30, trigger=binding)

    for workflow, word in [
        (trigger({"files": True}, secret=None), "secret_env or allowed_ips"),
        (trigger({"files": True, "raw_body": True}), "not both"),
    ]:
        refused = save(base, workflow, status=400)
        assert word in refused["message"], refused
    # An address list is enough.
    save(base, trigger({"files": True, "allowed_ips": ["127.0.0.1"]}, secret=None))


def test_call_and_its_files(base):
    """The test URL stores files only for the call an editor is listening for."""
    draft = hooked(base, "draft", options={"files": True})
    before = len(files(base))
    parts = [("scan", "t.txt", "text/plain", b"test call")]
    status, refused, _ = post_form(base, TEST + "p156-draft", parts)
    assert status == 404 and refused["error"] == "not_listening", (status, refused)
    assert len(files(base)) == before, "a test call nobody listened for left a file"
    listen(base, draft)
    out = started(base, post_form(base, TEST + "p156-draft", parts))
    assert raw(base, out["file_id"]) == b"test call"
    # The editor is shown what the workflow was handed: the file by its id, not its content.
    received = settled(base, draft)["received"]
    assert received["body"]["attachments"][0]["file_id"] == out["file_id"], received
    assert "test call" not in json.dumps(received)


def in_its_own_workspace_and_handed_on(base, address):
    """The file lands in the workflow's workspace and the next step sends it on by its id."""
    call(base, "/api/workspaces", method="POST", status=201, payload={"id": OTHER, "name": "Other"})
    before = len(files(base))
    hooked(base, "relay", options={"files": True}, workspace=OTHER, nodes=[
        {"id": "send", "kind": "http", "retry": {"max_retries": 0, "backoff_ms": 10},
         "http": {"method": "POST", "url": f"{address}/p156-relay", "allow_private_hosts": True, "timeout_ms": 30000,
                  "body_multipart": [{"name": "title", "value": "{{input.title}}"},
                                     {"name": "copy", "file_id": "{{input.file_id}}"}]}}])
    status, answer, _ = post_form(base, LIVE + "p156-relay", [("title", None, None, b"relayed"), ("scan", "r.bin", None, BLOB)])
    assert status == 200 and answer["ok"] is True, (status, answer)
    run = wait_run(base, answer["run_id"])
    assert run["state"] == "succeeded", run
    [got] = [item for item in RECEIVED if item["path"] == "/p156-relay"]
    assert [(part["name"], part["filename"]) for part in got["parts"]] == [("title", None), ("copy", "r.bin")], got
    assert got["parts"][0]["content"] == b"relayed" and got["parts"][1]["content"] == BLOB
    file_id = step(run, "start")["output"]["file_id"]
    assert [item["id"] for item in files(base, OTHER)] == [file_id] and len(files(base)) == before
    # A full vault refuses the call and keeps nothing of it.
    for n in range(255):
        call(base, f"/api/files/upload?workspace_id={OTHER}", method="POST", payload={
            "workspace_id": OTHER, "filename": f"f{n}.txt", "mime_type": "text/plain", "content_base64": "eA=="})
    status, refused, _ = post_form(base, LIVE + "p156-relay", [("scan", "one.bin", None, b"1"), ("scan", "two.bin", None, b"2")])
    assert status == 400 and refused["message"] == "files: workspace file vault is full", (status, refused)
    assert len(files(base, OTHER)) == 256


def main():
    receiver = ThreadingHTTPServer(("127.0.0.1", 0), Receiver)
    threading.Thread(target=receiver.serve_forever, daemon=True).start()
    address = f"http://127.0.0.1:{receiver.server_port}"
    os.environ["P156_SECRET"] = SECRET
    report = {}
    try:
        with TemporaryDirectory() as tmp, launch(test_binary(), Path(tmp) / "inbox.sqlite") as base:
            known = a_form_with_files(base)
            a_body_that_is_one_file(base, known)
            refused_before_anything_is_kept(base)
            without_the_option(base)
            refused_when_saved(base)
            test_call_and_its_files(base)
            report["files_kept"] = len(files(base))
            in_its_own_workspace_and_handed_on(base, address)
    finally:
        os.environ.pop("P156_SECRET", None)
        receiver.shutdown()
    print(json.dumps({"studio_phase156_webhook_files": "passed", **report}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
