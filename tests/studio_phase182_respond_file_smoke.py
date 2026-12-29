"""A `respond` step that answers a webhook with a file of the File Vault,
through the real server: the bytes as stored, handed over as a download unless
the file is one a browser may show; the run keeps the file's id and not its
bytes; the file has to be in the workflow's own workspace; and an id the
caller wrote in the request is refused, since file ids can be guessed."""

import base64
import hashlib
import http.client
import json
import os
import sqlite3
import sys
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.parse import urlparse
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

CHECKS = 0
FROM_CALLER = "invalid_output: respond with a file: the file id is written in the caller's request."
MISSING = "invalid_output: respond with a file: no file with that id is in this workspace's File Vault"
NO_ID = "invalid_output: respond with a file: file_id did not give the id of a file"
PDF = b"%PDF-1.4\n% p182 quarterly report\n" + bytes(range(256)) * 4 + b"\n%%EOF\n"
PNG = base64.b64decode(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==")
PAGE = b"<!doctype html><title>p182</title><script>document.title='p182 ran'</script><h1>p182 page</h1>"
NOTES = "p182 notes: plain text, sent as it is stored.\n".encode()
OTHERS = b"p182 a file of another workspace: never handed over by this one"


def check(condition, detail=None):
    global CHECKS
    CHECKS += 1
    assert condition, detail


def call(base, path, *, method="GET", payload=None, status=200, timeout=40):
    body = None if payload is None else json.dumps(payload).encode()
    headers = {"Content-Type": "application/json"} if body is not None else {}
    try:
        response = urlopen(Request(base + path, body, headers, method=method), timeout=timeout)
    except HTTPError as error:
        response = error
    with response:
        data = response.read()
        assert response.status == status, (method, path, response.status, status, data[:600])
        return json.loads(data) if data else None


def hook(base, path, payload=None, method="POST", query=""):
    """One webhook call, read as sent."""
    target = urlparse(base)
    connection = http.client.HTTPConnection(target.hostname, target.port, timeout=40)
    try:
        body = json.dumps(payload if payload is not None else {}).encode()
        connection.request(method, "/api/webhooks/" + path + query, body, {"Content-Type": "application/json"})
        response = connection.getresponse()
        raw = response.read()
        return {"status": response.status, "body": raw,
                "headers": {name.lower(): value for name, value in response.getheaders()}}
    finally:
        connection.close()


def upload(base, filename, content, mime=None, workspace=None):
    payload = {"filename": filename, "content_base64": base64.b64encode(content).decode()}
    if mime:
        payload["mime_type"] = mime
    if workspace:
        payload["workspace_id"] = workspace
    stored = call(base, "/api/files/upload", method="POST", payload=payload)
    stored = stored.get("file", stored)
    check(stored["id"].startswith("file-") and stored["size_bytes"] == len(content), stored)
    return stored


def respond(node_id="reply", **binding):
    extra = {key: binding.pop(key) for key in ("pin_enabled", "pinned_output", "permission_mode") if key in binding}
    return {"id": node_id, "kind": "transform", "transform": {"operation": "respond", **binding}, **extra}


def workflow(workflow_id, nodes):
    ordered = [{"id": "start", "kind": "trigger",
                "trigger": {"trigger_type": "webhook", "path": workflow_id, "method": "POST",
                            "response_mode": "respond_node"}}, *nodes]
    return {
        "schema_version": 29, "id": workflow_id, "name": workflow_id, "permission_mode": "full_access",
        "nodes": ordered,
        "edges": [{"from": a["id"], "from_port": "main", "to": b["id"], "to_port": "main"}
                  for a, b in zip(ordered, ordered[1:])]}


def publish(base, document, workspace=None):
    """Saves a webhook workflow and registers its trigger."""
    scope = f"?workspace_id={workspace}" if workspace else ""
    call(base, "/api/workflows" + scope, method="POST", status=201,
         payload={"workflow": document, "expected_revision": None})
    synced = call(base, "/api/triggers/sync" + scope, method="POST",
                  payload={"workflow_id": document["id"], "workflow": document})
    check(len(synced["triggers"]) == 1, synced)
    return synced["triggers"][0]


def refused(base, document):
    """What saving a workflow is refused with."""
    answer = call(base, "/api/workflows", method="POST", status=400,
                  payload={"workflow": document, "expected_revision": None})
    return answer.get("message") or json.dumps(answer)


def unreadable(base, document, field):
    """A document whose shape is not a workflow's is not read at all."""
    request = Request(base + "/api/workflows", json.dumps({"workflow": document, "expected_revision": None}).encode(),
                      {"Content-Type": "application/json"}, method="POST")
    try:
        urlopen(request, timeout=40).close()
    except HTTPError as error:
        with error:
            said = error.read().decode()
            check(error.code == 422 and field in said, (error.code, said[:300]))
            return
    raise AssertionError(("saved", document))


def last_run(base, registration, count):
    """The run of the trigger's newest fire, once `count` fires are recorded."""
    deadline = time.time() + 20
    while time.time() < deadline:
        events = call(base, f"/api/triggers/{registration['id']}/events")
        if len(events) >= count:
            run_id = max(event["run_id"] for event in events)
            while time.time() < deadline:
                run = call(base, f"/api/runs/{run_id}")
                if run["state"] in {"succeeded", "dead_letter", "cancelled"}:
                    return run
                time.sleep(0.05)
        time.sleep(0.05)
    raise AssertionError(("the fire was not recorded", registration["id"]))


def step(run, node_id="reply"):
    return next(item for item in run["steps"] if item["node_id"] == node_id)


def is_webhook_reply(answer):
    """Every webhook reply is a document of its own origin that runs nothing and is not kept."""
    policy = answer["headers"]["content-security-policy"]
    check(policy.startswith("sandbox;") and "default-src 'none'" in policy, policy)
    check(answer["headers"]["x-content-type-options"] == "nosniff", answer["headers"])
    check(answer["headers"]["cache-control"] == "no-store", answer["headers"])


def is_failure_without_the_file(answer, *contents):
    check(answer["status"] == 500 and answer["headers"]["content-type"] == "application/json", answer)
    said = json.loads(answer["body"])
    check(said["ok"] is False and said["code"] == "run_failed" and set(said) == {"ok", "code", "message", "run_id"}, said)
    check("content-disposition" not in answer["headers"], answer["headers"])
    for content in contents:
        check(content not in answer["body"] and content[:24] not in answer["body"], answer["body"][:200])
    return said


def handed_over(base, files):
    # 1. A fixed file: the bytes as stored, as a download, with the step's status and headers.
    report = files["report"]
    fixed = publish(base, workflow("p182-fixed", [
        respond(content_type="file", file_id=report["id"], status_code=201,
                headers={"X-Report": "{{input.quarter}}"})]))
    answer = hook(base, "p182-fixed", {"quarter": "Q3"})
    check(answer["status"] == 201 and answer["body"] == PDF, (answer["status"], answer["headers"], answer["body"][:60]))
    check(answer["headers"]["content-type"] == "application/pdf", answer["headers"])
    check(answer["headers"]["content-disposition"] == 'attachment; filename="report q3.pdf"', answer["headers"])
    check(answer["headers"]["content-length"] == str(len(PDF)) and answer["headers"]["x-report"] == "Q3", answer["headers"])
    is_webhook_reply(answer)
    # The run names the file and does not carry it.
    run = last_run(base, fixed, 1)
    check(run["state"] == "succeeded", run)
    check(step(run)["output"]["webhook_response"] == {
        "status": 201, "content_type": "file", "headers": {"X-Report": "Q3"},
        "file": {"id": report["id"], "inline": False}}, step(run))
    kept = json.dumps(run)
    check("p182 quarterly report" not in kept and base64.b64encode(PDF[:30]).decode() not in kept)
    # The same file again: nothing was used up.
    check(hook(base, "p182-fixed", {"quarter": "Q4"})["body"] == PDF)

    # 2. An id a step of the workflow found, and a file a browser may show.
    found = publish(base, workflow("p182-found", [
        {"id": "pick", "kind": "set", "fields": {"chart_file": files["chart"]["id"]}},
        respond(content_type="file", file_id=" {{input.chart_file}} ", file_inline=True)]))
    answer = hook(base, "p182-found", {"wanted": "the chart"})
    check(answer["status"] == 200 and answer["body"] == PNG, (answer["status"], answer["headers"]))
    check(answer["headers"]["content-type"] == "image/png", answer["headers"])
    check(answer["headers"]["content-disposition"] == 'inline; filename="chart.png"', answer["headers"])
    is_webhook_reply(answer)
    check(step(last_run(base, found, 1))["output"]["webhook_response"]["file"] ==
          {"id": files["chart"]["id"], "inline": True})

    # 3. Plain text shown in place is sent as UTF-8 text.
    publish(base, workflow("p182-notes", [
        respond(content_type="file", file_id=files["notes"]["id"], file_inline=True)]))
    answer = hook(base, "p182-notes")
    check(answer["body"] == NOTES and answer["headers"]["content-type"] == "text/plain; charset=utf-8", answer["headers"])
    check(answer["headers"]["content-disposition"] == 'inline; filename="notes.txt"', answer["headers"])

    # 4. A page is a download, asked to be shown or not, whatever header the step writes.
    publish(base, workflow("p182-page", [
        respond(content_type="file", file_id=files["page"]["id"], file_inline=True,
                headers={"Content-Disposition": "inline", "X-Kept": "yes"})]))
    answer = hook(base, "p182-page")
    check(answer["status"] == 200 and answer["body"] == PAGE, answer)
    check(answer["headers"]["content-disposition"] == 'attachment; filename="page.html"', answer["headers"])
    check(answer["headers"]["content-type"] == "text/html" and answer["headers"]["x-kept"] == "yes", answer["headers"])
    is_webhook_reply(answer)

    # 5. A megabyte comes back whole.
    big = os.urandom(1024 * 1024)
    stored = upload(base, "big.bin", big)
    publish(base, workflow("p182-big", [respond(content_type="file", file_id=stored["id"])]))
    answer = hook(base, "p182-big")
    check(hashlib.sha256(answer["body"]).hexdigest() == hashlib.sha256(big).hexdigest() == stored["sha256"],
          (len(answer["body"]), stored))
    check(answer["headers"]["content-type"] == "application/octet-stream", answer["headers"])
    check(answer["headers"]["content-disposition"] == 'attachment; filename="big.bin"', answer["headers"])

    # 6. 204 carries nothing, a file included.
    publish(base, workflow("p182-empty", [
        respond(content_type="file", file_id=report["id"], status_code=204)]))
    answer = hook(base, "p182-empty")
    check(answer["status"] == 204 and answer["body"] == b"" and "content-disposition" not in answer["headers"], answer)

    # 7. The other ways of answering are what they were.
    publish(base, workflow("p182-json", [respond(value_path=["order"], status_code=202)]))
    answer = hook(base, "p182-json", {"order": {"id": "A-17"}})
    check(answer["status"] == 202 and json.loads(answer["body"]) == {"id": "A-17"}, answer)
    check(answer["headers"]["content-type"] == "application/json" and "content-disposition" not in answer["headers"])
    publish(base, workflow("p182-text", [respond(template="order {{input.order.id}} received")]))
    answer = hook(base, "p182-text", {"order": {"id": "A-17"}})
    check(answer["body"] == b"order A-17 received" and answer["headers"]["content-type"] == "text/plain; charset=utf-8")


def not_handed_over(base, files):
    report = files["report"]["id"]
    # 1. The caller does not choose the file: an id written in the request is refused,
    #    wherever it was written and however the step came by it.
    named = publish(base, workflow("p182-named", [
        respond(content_type="file", file_id="{{input.wanted}}")]))
    answer = hook(base, "p182-named", {"wanted": report})
    said = is_failure_without_the_file(answer, PDF)
    run = call(base, f"/api/runs/{said['run_id']}")
    check(run["state"] == "dead_letter" and step(run)["failure"].startswith(FROM_CALLER), step(run))
    check(not step(run).get("output"), step(run))
    check(last_run(base, named, 1)["id"] == said["run_id"])
    # Written with spaces around it, deep in the body, in the query, or copied by a step.
    for count, sent in enumerate([{"wanted": f"  {report} "}, {"wanted": report, "deep": {"list": [report]}}], 2):
        said = is_failure_without_the_file(hook(base, "p182-named", sent), PDF)
        check(step(call(base, f"/api/runs/{said['run_id']}"))["failure"].startswith(FROM_CALLER))
    publish(base, workflow("p182-query", [
        respond(content_type="file", file_id="{{input.webhook.query.f}}")]))
    said = is_failure_without_the_file(hook(base, "p182-query", {}, query=f"?f={report}"), PDF)
    check(step(call(base, f"/api/runs/{said['run_id']}"))["failure"].startswith(FROM_CALLER))
    publish(base, workflow("p182-copied", [
        {"id": "copy", "kind": "transform",
         "transform": {"operation": "template", "template": "{{input.wanted}}", "output_field": "chosen"}},
        respond(content_type="file", file_id="{{input.chosen}}")]))
    answer = hook(base, "p182-copied", {"wanted": report})
    said = is_failure_without_the_file(answer, PDF)
    failure = step(call(base, f"/api/runs/{said['run_id']}"))["failure"]
    check(failure.startswith(FROM_CALLER), failure)
    # The same workflow hands over what the caller did not name: the id is in a fixed field here.
    publish(base, workflow("p182-keyed", [
        {"id": "pick", "kind": "set", "fields": {"by_name": {"q3": report}}},
        respond(content_type="file", file_id="{{input.by_name.q3}}")]))
    answer = hook(base, "p182-keyed", {"wanted": "q3"})
    check(answer["status"] == 200 and answer["body"] == PDF, (answer["status"], answer["body"][:80]))
    # And refuses it once the caller writes the id itself.
    is_failure_without_the_file(hook(base, "p182-keyed", {"wanted": "q3", "also": report}), PDF)

    # 2. A file of another workspace is not there for this one.
    other = files["others"]["id"]
    crossing = publish(base, workflow("p182-crossing", [respond(content_type="file", file_id=other)]))
    said = is_failure_without_the_file(hook(base, "p182-crossing"), OTHERS)
    check(step(call(base, f"/api/runs/{said['run_id']}"))["failure"] == MISSING)
    check(last_run(base, crossing, 1)["state"] == "dead_letter")
    # In its own workspace the same file is handed over.
    publish(base, workflow("p182-own", [respond(content_type="file", file_id=other)]), "p182-other")
    answer = hook(base, "p182-own")
    check(answer["status"] == 200 and answer["body"] == OTHERS, (answer["status"], answer["body"][:80]))
    check(answer["headers"]["content-disposition"] == 'attachment; filename="others.txt"', answer["headers"])
    # And the first workspace's file is not there for the second.
    publish(base, workflow("p182-back", [respond(content_type="file", file_id=report)]), "p182-other")
    said = is_failure_without_the_file(hook(base, "p182-back"), PDF)
    check(step(call(base, f"/api/runs/{said['run_id']}"))["failure"] == MISSING)

    # 3. No such file, and a placeholder that finds nothing.
    publish(base, workflow("p182-gone", [respond(content_type="file", file_id="file-1-1")]))
    said = is_failure_without_the_file(hook(base, "p182-gone"))
    check(step(call(base, f"/api/runs/{said['run_id']}"))["failure"] == MISSING)
    publish(base, workflow("p182-nothing", [respond(content_type="file", file_id="{{input.report.file_id}}")]))
    said = is_failure_without_the_file(hook(base, "p182-nothing"))
    check(step(call(base, f"/api/runs/{said['run_id']}"))["failure"] == NO_ID)

    # 4. A file deleted after its workflow was saved fails the step, and the caller is told nothing of it.
    temporary = upload(base, "temporary.txt", b"p182 here today")
    publish(base, workflow("p182-deleted", [respond(content_type="file", file_id=temporary["id"])]))
    check(hook(base, "p182-deleted")["body"] == b"p182 here today")
    call(base, f"/api/files/{temporary['id']}", method="DELETE", status=204)
    said = is_failure_without_the_file(hook(base, "p182-deleted"), b"p182 here today")
    check(step(call(base, f"/api/runs/{said['run_id']}"))["failure"] == MISSING)

    # 5. A pinned output is not looked at by the step: the file is looked for when the reply
    #    is sent, in the trigger's workspace and no other.
    pinned = {"webhook_response": {"status": 200, "content_type": "file", "headers": {},
                                   "file": {"id": other, "inline": True}}}
    publish(base, workflow("p182-pinned", [
        respond(content_type="file", file_id=report, pin_enabled=True, pinned_output=pinned)]))
    answer = hook(base, "p182-pinned")
    check(answer["status"] == 500 and OTHERS not in answer["body"] and PDF[:24] not in answer["body"], answer)
    said = json.loads(answer["body"])
    check(said["ok"] is False and said["code"] == "response_file_missing" and "run_id" in said, said)
    check("content-disposition" not in answer["headers"] and answer["headers"]["content-type"] == "application/json")
    # A pinned output that names a file of this workspace is sent.
    pinned["webhook_response"]["file"] = {"id": files["chart"]["id"], "inline": False}
    publish(base, workflow("p182-pinned-own", [
        respond(content_type="file", file_id=report, pin_enabled=True, pinned_output=pinned)]))
    answer = hook(base, "p182-pinned-own")
    check(answer["body"] == PNG and answer["headers"]["content-disposition"] == 'attachment; filename="chart.png"', answer)


def uploaded_in_the_same_call(base):
    """A file the call itself uploaded: its id stands in the call's body, so the step
    does not answer with it as it is. A limit, written down as one."""
    document = workflow("p182-upload", [respond(content_type="file", file_id="{{input.file_id}}")])
    document["schema_version"] = 30
    document["nodes"][0]["trigger"]["options"] = {"files": True, "allowed_ips": ["127.0.0.1"]}
    publish(base, document)
    sent = b"p182 sent with the call"
    body = (b'--p182\r\nContent-Disposition: form-data; name="scan"; filename="scan.txt"\r\n'
            b"Content-Type: text/plain\r\n\r\n" + sent + b"\r\n--p182--\r\n")
    target = urlparse(base)
    connection = http.client.HTTPConnection(target.hostname, target.port, timeout=40)
    try:
        connection.request("POST", "/api/webhooks/p182-upload", body,
                           {"Content-Type": "multipart/form-data; boundary=p182"})
        response = connection.getresponse()
        answer = {"status": response.status, "body": response.read(),
                  "headers": {name.lower(): value for name, value in response.getheaders()}}
    finally:
        connection.close()
    said = is_failure_without_the_file(answer, sent)
    run = call(base, f"/api/runs/{said['run_id']}")
    # The upload was stored and named in the body; the step found the id there.
    check(run["input"]["webhook"]["body"]["file_id"].startswith("file-"), run["input"])
    check(step(run)["failure"].startswith(FROM_CALLER), step(run))


def refused_when_saved(base, files):
    report = files["report"]["id"]
    alone = "respond sent as a file takes file_id and no body: clear template and value_path"
    needs = "respond sent as a file needs file_id"
    elsewhere = "file_id and file_inline belong to a respond step sent as a file (content_type: file)"
    for count, (binding, reason) in enumerate([
        (dict(content_type="file"), needs),
        (dict(content_type="file", file_id=""), needs),
        (dict(content_type="file", file_inline=True), needs),
        (dict(content_type="file", file_id="x" * 257), needs),
        (dict(content_type="file", file_id=report, template="and a body"), alone),
        (dict(content_type="file", file_id=report, value_path=["order"]), alone),
        (dict(file_id=report), elsewhere),
        (dict(content_type="json", file_id=report, value_path=["order"]), elsewhere),
        (dict(content_type="html", template="<p>x</p>", file_inline=False), elsewhere),
    ]):
        said = refused(base, workflow(f"p182-refused-{count}", [respond(**binding)]))
        check(reason in said, (binding, said))
    # On a step that does not answer a webhook, too.
    said = refused(base, workflow("p182-refused-pick", [
        {"id": "pick", "kind": "transform", "transform": {"operation": "pick", "keys": ["a"], "file_id": report}}]))
    check(elsewhere in said, said)
    # Not a text, not a yes or no, or a type that is not one.
    for binding, field in ((dict(content_type="file", file_id=7), "transform.file_id"),
                           (dict(content_type="file", file_id=report, file_inline="yes"), "transform.file_inline"),
                           (dict(content_type="binary", file_id=report), "transform.content_type")):
        unreadable(base, workflow("p182-refused-shape", [respond(**binding)]), field)
    listed = {item["id"] for item in call(base, "/api/workflows")}
    check(not any(name.startswith("p182-refused") for name in listed), listed)


def converted_from_n8n(base):
    export = {"name": "Report", "settings": {}, "nodes": [
        {"name": "Hook", "type": "n8n-nodes-base.webhook",
         "parameters": {"path": "p182-n8n", "httpMethod": "POST", "responseMode": "responseNode"}},
        {"name": "Answer", "type": "n8n-nodes-base.respondToWebhook",
         "parameters": {"respondWith": "binary", "options": {"responseCode": 200}}}],
        "connections": {"Hook": {"main": [[{"node": "Answer", "type": "main", "index": 0}]]}}}
    done = call(base, "/api/integrations/n8n/convert", method="POST", payload={"workflow": export})
    check(done["report"]["valid"] is True, done["report"])
    answer = next(node for node in done["workflow"]["nodes"] if node["id"] == "answer")
    # Nothing is guessed: the step answers without a body until a file is chosen.
    check(answer["transform"]["operation"] == "respond" and "file_id" not in answer["transform"]
          and answer["transform"].get("content_type") != "file", answer)
    noted = json.dumps(done["report"]["pending"])
    check("File Vault" in noted and "set Sent as to a file" in noted, noted)


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        database = Path(tmp) / "phase182.sqlite"
        with launch(binary, database) as base:
            call(base, "/api/workspaces", method="POST", status=201, payload={"id": "p182-other", "name": "Other"})
            files = {
                "report": upload(base, "report q3.pdf", PDF, "application/pdf"),
                "chart": upload(base, "chart.png", PNG, "image/png"),
                "page": upload(base, "page.html", PAGE, "text/html"),
                "notes": upload(base, "notes.txt", NOTES),
                "others": upload(base, "others.txt", OTHERS, workspace="p182-other"),
            }
            check(files["others"]["workspace_id"] == "p182-other" and files["report"]["workspace_id"] != "p182-other")
            handed_over(base, files)
            not_handed_over(base, files)
            uploaded_in_the_same_call(base)
            refused_when_saved(base, files)
            converted_from_n8n(base)
        connection = sqlite3.connect(database)
        try:
            check(connection.execute("PRAGMA user_version").fetchone()[0] == 72)
            # No run holds a file's bytes: the store names files.
            for (text,) in connection.execute("SELECT output FROM steps WHERE output IS NOT NULL"):
                check("p182 quarterly report" not in text and "p182 page" not in text, text[:200])
        finally:
            connection.close()
    print(json.dumps({"studio_phase182_respond_file": "passed", "checks": CHECKS}))


if __name__ == "__main__":
    sys.exit(main())
