"""Form bodies of the HTTP node, through the real server and a receiver that reads what arrives.

`body_form` is sent urlencoded, each value encoded after its template is filled
in. `body_multipart` is sent as multipart/form-data: texts, and files of the
workflow's own workspace read from the File Vault. Checked here against a local
receiver: the bytes that arrive, the names and types, that a file of another
workspace is not sent, what a failed step says, and that nothing of a file is
written to the run.
"""
import base64
import hashlib
import json
import os
import sys
import threading
from email.parser import BytesParser
from email.policy import HTTP
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import parse_qsl

from server_harness import launch, test_binary
from studio_phase25_api_smoke import call, wait_run

OTHER = "p154-other"
# 300 KiB that is not text: every byte value, and line breaks where a careless reader would cut.
BLOB = (bytes(range(256)) + b"\r\n--reddington-\r\n") * 1100
MARK = "P154-ONLY-IN-THE-FILE"
RECEIVED = []


class Receiver(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        kind = self.headers.get("Content-Type") or ""
        seen = {"path": self.path, "type": kind, "bytes": len(body), "authorization": self.headers.get("Authorization")}
        if kind.startswith("multipart/form-data"):
            parsed = BytesParser(policy=HTTP).parsebytes(b"Content-Type: " + kind.encode() + b"\r\n\r\n" + body)
            seen["parts"] = [{
                "name": part.get_param("name", header="content-disposition"),
                "filename": part.get_filename(),
                "type": part.get_content_type() if part.get("Content-Type") else None,
                "content": part.get_payload(decode=True),
            } for part in parsed.iter_parts()]
        elif kind == "application/x-www-form-urlencoded":
            seen["raw"] = body.decode()
            seen["fields"] = parse_qsl(body.decode(), keep_blank_values=True, strict_parsing=True)
        else:
            seen["raw"] = body.decode(errors="replace")
        RECEIVED.append(seen)
        answer = json.dumps({"got": seen["bytes"]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(answer)))
        self.end_headers()
        self.wfile.write(answer)

    do_PUT = do_POST


def upload(base, filename, content, mime, workspace=None):
    payload = {"filename": filename, "mime_type": mime, "content_base64": base64.b64encode(content).decode()}
    path = "/api/files/upload"
    if workspace:
        payload["workspace_id"] = workspace
        path += f"?workspace_id={workspace}"
    return call(base, path, method="POST", payload=payload, timeout=60)


def sender(workflow_id, receiver, http, method="POST"):
    return {
        "schema_version": 26, "id": workflow_id, "name": workflow_id, "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {"id": "send", "kind": "http", "retry": {"max_retries": 0, "backoff_ms": 10},
             "http": {"method": method, "url": f"{receiver}/{workflow_id}", "allow_private_hosts": True, **http}},
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "send", "to_port": "main"}],
    }


def save(base, workflow, status=201, workspace=None):
    path = "/api/workflows" + (f"?workspace_id={workspace}" if workspace else "")
    return call(base, path, method="POST", status=status, payload={"workflow": workflow, "expected_revision": None})


def run(base, workflow_id, payload):
    queued = call(base, "/api/runs", method="POST", status=202, payload={"workflow_id": workflow_id, "input": payload})
    return wait_run(base, queued["run_id"], {"succeeded", "failed", "dead_letter", "cancelled"}, timeout=60)


def sent(workflow_id):
    return [item for item in RECEIVED if item["path"] == f"/{workflow_id}"]


def step(view, node_id="send"):
    return next(item for item in view["steps"] if item["node_id"] == node_id)


def form_fields(base, receiver):
    save(base, sender("p154-form", receiver, {"body_form": {
        "grant_type": "client_credentials", "note": "{{input.note}}", "empty": "", "a b": "ç ü"}}))
    # What a field of the input holds cannot add a field or end one.
    view = run(base, "p154-form", {"note": "tea & cake=2\nadmin=1"})
    assert view["state"] == "succeeded", view
    [got] = sent("p154-form")
    assert got["type"] == "application/x-www-form-urlencoded", got
    assert sorted(got["fields"]) == sorted([("grant_type", "client_credentials"), ("note", "tea & cake=2\nadmin=1"),
                                            ("empty", ""), ("a b", "ç ü")]), got["fields"]
    assert got["raw"].count("&") == 3 and "admin=1" not in got["raw"].split("&"), got["raw"]
    assert step(view)["output"]["body_json_or_text"] == {"got": got["bytes"]}, step(view)


def multipart_with_files(base, receiver, tmp):
    picture = upload(base, "pixel one.png", BLOB[:700], "image/png")
    blob = upload(base, "data.bin", BLOB, "application/octet-stream")
    notes = upload(base, "notes.txt", f"line one\n{MARK}\n".encode(), "text/plain")
    save(base, sender("p154-upload", receiver, {"body_multipart": [
        {"name": "purpose", "value": "for {{input.who}}"},
        {"name": "file", "file_id": "{{input.file_id}}"},
        {"name": "renamed", "file_id": blob["id"], "filename": "report.dat", "content_type": "application/x-report"},
        {"name": "notes", "file_id": notes["id"]},
        {"name": "empty", "value": ""},
    ]}))
    view = run(base, "p154-upload", {"who": "Ada \"quoted\"\r\nX-Injected: 1", "file_id": picture["id"]})
    assert view["state"] == "succeeded", view
    [got] = sent("p154-upload")
    assert got["type"].startswith("multipart/form-data; boundary=reddington-"), got["type"]
    parts = got["parts"]
    assert [part["name"] for part in parts] == ["purpose", "file", "renamed", "notes", "empty"], parts
    # A text is a body, never a header: what the input held arrives as text.
    assert parts[0]["content"] == b'for Ada "quoted"\r\nX-Injected: 1' and parts[0]["filename"] is None, parts[0]
    assert (parts[1]["filename"], parts[1]["type"], parts[1]["content"]) == ("pixel one.png", "image/png", BLOB[:700])
    assert (parts[2]["filename"], parts[2]["type"]) == ("report.dat", "application/x-report"), parts[2]
    # Every byte of the larger file, in order.
    assert hashlib.sha256(parts[2]["content"]).hexdigest() == hashlib.sha256(BLOB).hexdigest() == blob["file"]["sha256"]
    assert (parts[3]["filename"], parts[3]["type"]) == ("notes.txt", "text/plain"), parts[3]
    assert parts[3]["content"].decode() == f"line one\n{MARK}\n" and parts[4]["content"] == b""
    assert got["bytes"] > len(BLOB), got["bytes"]

    # The run records what the receiver answered; nothing of a file, no path of the server.
    events = call(base, f"/api/runs/{view['id']}/events")
    text = json.dumps([view, events])
    assert MARK not in text and str(tmp) not in text and "safe_relpath" not in text, "a file reached the run"
    assert step(view)["output"]["status"] == 200, step(view)
    return picture, blob


def refusals_at_run_time(base, receiver, picture):
    save(base, sender("p154-by-id", receiver, {"body_multipart": [
        {"name": "file", "file_id": "{{input.file_id}}"}]}))
    before = len(RECEIVED)
    # No such file, an id that is no id, and nothing at all: the step fails and says which part.
    for file_id in ("wf_does_not_exist", "../../etc/passwd", "", "/etc/passwd"):
        view = run(base, "p154-by-id", {"file_id": file_id})
        assert view["state"] == "dead_letter", (file_id, view)
        failed = step(view)
        if file_id.strip():
            assert failed["failure"] == 'invalid_output: body_multipart: part "file" names no file of this workspace\'s File Vault', failed
        else:
            assert failed["failure"].startswith("invalid_output"), failed
    assert len(RECEIVED) == before, "a request was sent without its file"

    # A file of another workspace is not found by a workflow of this one, and the other way round.
    call(base, "/api/workspaces", method="POST", status=201, payload={"id": OTHER, "name": "Other"})
    theirs = upload(base, "theirs.txt", b"P154-OTHER-WORKSPACE", "text/plain", workspace=OTHER)
    view = run(base, "p154-by-id", {"file_id": theirs["id"]})
    assert view["state"] == "dead_letter" and "names no file" in step(view)["failure"], view
    save(base, sender("p154-theirs", receiver, {"body_multipart": [
        {"name": "file", "file_id": "{{input.file_id}}"}]}), workspace=OTHER)
    view = run(base, "p154-theirs", {"file_id": picture["id"]})
    assert view["state"] == "dead_letter" and "names no file" in step(view)["failure"], view
    assert len(RECEIVED) == before
    view = run(base, "p154-theirs", {"file_id": theirs["id"]})
    assert view["state"] == "succeeded" and sent("p154-theirs")[0]["parts"][0]["content"] == b"P154-OTHER-WORKSPACE", view

    # A file removed from the vault after the workflow was saved.
    gone = upload(base, "gone.txt", b"soon gone", "text/plain")
    call(base, f"/api/files/{gone['id']}", method="DELETE", status=204)
    view = run(base, "p154-by-id", {"file_id": gone["id"]})
    assert view["state"] == "dead_letter" and "names no file" in step(view)["failure"], view

    # A text that turns out to be a credential is not sent.
    save(base, sender("p154-secret", receiver, {"body_multipart": [{"name": "note", "value": "{{input.note}}"}]}))
    view = run(base, "p154-secret", {"note": "sk-" + "p6Q7" * 6})
    assert view["state"] == "dead_letter" and not sent("p154-secret"), view


def refusals_when_saved(base, receiver):
    cases = [
        ({"body_json": {"a": 1}, "body_form": {"a": "1"}}, "one body"),
        ({"body_text": "a", "body_multipart": [{"name": "a", "value": "1"}]}, "one body"),
        ({"body_form": {"a": "1"}, "headers": {"Content-Type": "text/plain"}}, "own Content-Type"),
        ({"body_multipart": [{"name": "a\"b", "value": "1"}]}, "without quotes"),
        ({"body_multipart": [{"name": "a", "value": "1", "file_id": "wf_1"}]}, "one of them"),
        ({"body_multipart": [{"name": "a", "file_id": "wf_1", "filename": "../x"}]}, "plain file name"),
        ({"body_multipart": [{"name": "a", "file_id": "wf_1", "content_type": "text/plain\r\nX: 1"}]}, "image/png"),
        ({"body_multipart": [{"name": f"f{n}", "file_id": "wf_1"} for n in range(5)]}, "up to 4 files"),
        ({"body_multipart": [{"name": f"p{n}", "value": "v"} for n in range(17)]}, "up to 16 parts"),
        ({"body_multipart": [{"name": "a", "file_id": "wf_1"}],
          "pagination": {"mode": "page_number", "param": "page"}}, "page after page"),
        ({"body_form": {"note": "sk-" + "p6Q7" * 6}}, "secret material"),
    ]
    for http, word in cases:
        refused = save(base, sender("p154-bad", receiver, http), status=400)
        assert word in refused["message"], (http, refused)
    # A field a part does not have is refused, not ignored: a path is never taken from the workflow.
    data, response = call(base, "/api/workflows", method="POST", status={400, 422}, raw=True, payload={
        "workflow": sender("p154-bad", receiver, {"body_multipart": [{"name": "a", "value": "1", "path": "/etc/passwd"}]}),
        "expected_revision": None})
    assert b"path" in data, data
    # A workflow from before this change is read and saved as it was.
    old = sender("p154-old", receiver, {"body_json": {"a": "{{input.a}}"}})
    save(base, old)
    stored = call(base, "/api/workflows/p154-old")
    stored = stored.get("workflow", stored)
    http = next(node for node in stored["nodes"] if node["id"] == "send")["http"]
    assert "body_form" not in http and "body_multipart" not in http, http
    view = run(base, "p154-old", {"a": "x"})
    assert view["state"] == "succeeded" and sent("p154-old")[0]["raw"] == '{"a":"x"}', view


def files_together(base, receiver):
    """Four files are sent; more than 10 MiB of them together is refused before anything is sent."""
    big = bytes(4 * 1024 * 1024)
    ids = [upload(base, f"big{n}.bin", big + bytes([n]), "application/octet-stream")["id"] for n in range(3)]
    save(base, sender("p154-heavy", receiver, {"timeout_ms": 30000, "body_multipart": [
        {"name": f"f{n}", "file_id": file_id} for n, file_id in enumerate(ids)]}))
    view = run(base, "p154-heavy", {})
    assert view["state"] == "dead_letter", view
    assert step(view)["failure"] == "invalid_output: body_multipart: the files weigh more than 10 MiB together", step(view)
    assert not sent("p154-heavy")
    save(base, sender("p154-two", receiver, {"timeout_ms": 30000, "body_multipart": [
        {"name": f"f{n}", "file_id": file_id} for n, file_id in enumerate(ids[:2])]}))
    view = run(base, "p154-two", {})
    assert view["state"] == "succeeded", view
    [got] = sent("p154-two")
    assert [len(part["content"]) for part in got["parts"]] == [len(big) + 1] * 2, got["bytes"]
    return got["bytes"]


def with_a_credential(base, receiver, picture):
    """The node's credential goes with a form as with any body, and is not in the run."""
    token = os.environ["P154_TOKEN"]
    save(base, sender("p154-auth", receiver, {"auth_env_var": "P154_TOKEN", "body_multipart": [
        {"name": "file", "file_id": picture["id"]}]}))
    view = run(base, "p154-auth", {})
    assert view["state"] == "succeeded", view
    assert sent("p154-auth")[0]["authorization"] == f"Bearer {token}"
    assert token not in json.dumps(view)


def imported_from_curl(base, receiver):
    read = call(base, "/api/integrations/curl/import", method="POST", payload={"command": (
        f"curl {receiver}/p154-curl -H 'Content-Type: multipart/form-data' -F purpose=assistants "
        "-F 'file=@report.pdf' --form-string 'raw=@kept'")})
    http = read["http"]
    assert http["body_multipart"] == [{"name": "purpose", "value": "assistants"}, {"name": "raw", "value": "@kept"}], http
    assert "headers" not in http and http["method"] == "POST", http
    assert [item["name"] for item in read["left_out"]] == ["-F name=@file"], read["left_out"]
    # What was imported is a node that saves and runs.
    save(base, sender("p154-curl", receiver, {"body_multipart": http["body_multipart"]}))
    view = run(base, "p154-curl", {})
    assert view["state"] == "succeeded", view
    assert [(part["name"], part["content"]) for part in sent("p154-curl")[0]["parts"]] == [
        ("purpose", b"assistants"), ("raw", b"@kept")]


def main():
    receiver = ThreadingHTTPServer(("127.0.0.1", 0), Receiver)
    threading.Thread(target=receiver.serve_forever, daemon=True).start()
    address = f"http://127.0.0.1:{receiver.server_port}"
    report = {}
    # Set before the server starts: it reads the variable when the step runs.
    os.environ["P154_TOKEN"] = "p154-bearer-" + "z9" * 12
    try:
        with TemporaryDirectory() as tmp, launch(test_binary(), Path(tmp) / "forms.sqlite") as base:
            form_fields(base, address)
            picture, _ = multipart_with_files(base, address, tmp)
            refusals_at_run_time(base, address, picture)
            refusals_when_saved(base, address)
            report["two_files_bytes"] = files_together(base, address)
            with_a_credential(base, address, picture)
            imported_from_curl(base, address)
    finally:
        os.environ.pop("P154_TOKEN", None)
        receiver.shutdown()
    report["requests_received"] = len(RECEIVED)
    print(json.dumps({"studio_phase154_http_form_body": "passed", **report}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
