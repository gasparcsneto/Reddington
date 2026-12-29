"""A `respond` step that answers a webhook with a file of the File Vault,
through the real server: the bytes as stored, handed over as a download unless
the file is one a browser may show; the run keeps the file's id and not its
bytes. The saved workflow names the file, as it is: an id filled in from the
run is refused when saved. What allows the file is looked at again when the
reply is sent, so a webhook, a workflow or a file that changed while the run
went on hands nothing over, and the caller is not told what changed."""

import base64
import hashlib
import http.client
import json
import os
import sqlite3
import subprocess
import sys
import threading
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.parse import urlparse
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

CHECKS = 0
# Long enough for every call to be queued and every change made on a slow runner.
WAIT_MS = 6_000
MISSING = "invalid_output: respond with a file: no file with that id is in this workspace's File Vault"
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
        names = [name.lower() for name, _ in response.getheaders()]
        check(len(names) == len(set(names)), ("a header sent twice", response.getheaders()))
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


def is_file_withheld(answer, run_id=None, *, private=()):
    """The one answer for a file that may not be handed over: no reason, no name, no bytes,
    and nothing of what the step wrote for the caller."""
    check(answer["status"] == 500 and answer["headers"]["content-type"] == "application/json", answer)
    said = json.loads(answer["body"])
    check({key: said[key] for key in ("ok", "code", "message")} == {
        "ok": False, "code": "response_file_unavailable",
        "message": "The file this workflow answers with cannot be handed over"}, said)
    check(set(said) == {"ok", "code", "message", "run_id"}, said)
    check("content-disposition" not in answer["headers"] and "x-step" not in answer["headers"], answer["headers"])
    is_webhook_reply(answer)
    sent = answer["body"].decode() + json.dumps(answer["headers"])
    for text in private:
        check(text not in sent, (text, sent))
    return said["run_id"]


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

    # 2. A file a browser may show.
    shown = publish(base, workflow("p182-shown", [
        respond(content_type="file", file_id=files["chart"]["id"], file_inline=True)]))
    answer = hook(base, "p182-shown", {"wanted": "the chart"})
    check(answer["status"] == 200 and answer["body"] == PNG, (answer["status"], answer["headers"]))
    check(answer["headers"]["content-type"] == "image/png", answer["headers"])
    check(answer["headers"]["content-disposition"] == 'inline; filename="chart.png"', answer["headers"])
    is_webhook_reply(answer)
    check(step(last_run(base, shown, 1))["output"]["webhook_response"]["file"] ==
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
    # 1. The caller picks among the files the workflow names, by branch, and gets no other:
    #    one respond step for each file, and the ids stand in the saved workflow.
    document = workflow("p182-branch", [])
    document["nodes"] += [
        {"id": "which", "kind": "condition",
         "predicate": {"op": "eq", "path": ["wanted"], "value": "report"}},
        respond("one", content_type="file", file_id=report),
        respond("two", content_type="file", file_id=files["notes"]["id"])]
    document["edges"] = [
        {"from": "start", "from_port": "main", "to": "which", "to_port": "main"},
        {"from": "which", "from_port": "true", "to": "one", "to_port": "main"},
        {"from": "which", "from_port": "false", "to": "two", "to_port": "main"}]
    publish(base, document)
    check(hook(base, "p182-branch", {"wanted": "report"})["body"] == PDF)
    for wanted in ("notes", files["chart"]["id"], files["others"]["id"], "{{input.wanted}}", ""):
        answer = hook(base, "p182-branch", {"wanted": wanted, "file_id": files["chart"]["id"]})
        check(answer["status"] == 200 and answer["body"] == NOTES, (wanted, answer["status"], answer["body"][:80]))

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

    # 3. No such file.
    publish(base, workflow("p182-gone", [respond(content_type="file", file_id="file-1-1")]))
    said = is_failure_without_the_file(hook(base, "p182-gone"))
    check(step(call(base, f"/api/runs/{said['run_id']}"))["failure"] == MISSING)

    # 4. A file deleted after its workflow was saved fails the step, and the caller is told nothing of it.
    temporary = upload(base, "temporary.txt", b"p182 here today")
    publish(base, workflow("p182-deleted", [respond(content_type="file", file_id=temporary["id"])]))
    check(hook(base, "p182-deleted")["body"] == b"p182 here today")
    call(base, f"/api/files/{temporary['id']}", method="DELETE", status=204)
    said = is_failure_without_the_file(hook(base, "p182-deleted"), b"p182 here today")
    check(step(call(base, f"/api/runs/{said['run_id']}"))["failure"] == MISSING)

    # 5. A pinned output is not looked at by the step. What it names is handed over only
    #    if the step itself names it: not a file of another workspace, and not a private
    #    file of this one.
    def pinned_to(name, file_id, own):
        output = {"webhook_response": {"status": 200, "content_type": "file", "headers": {"X-Step": "wrote this"},
                                       "file": {"id": file_id, "inline": True}}}
        publish(base, workflow(name, [
            respond(content_type="file", file_id=own, pin_enabled=True, pinned_output=output)]))
        return hook(base, name)

    is_file_withheld(pinned_to("p182-pin-other", other, report), private=("p182 a file", "others.txt", other))
    is_file_withheld(pinned_to("p182-pin-private", files["notes"]["id"], report),
                     private=("p182 notes", "notes.txt", files["notes"]["id"], "report"))
    # Named by both and in another workspace, or not there at all: the same answer.
    is_file_withheld(pinned_to("p182-pin-crossing", other, other), private=("p182 a file", "others.txt", other))
    is_file_withheld(pinned_to("p182-pin-gone", "file-1-1", "file-1-1"))
    answer = pinned_to("p182-pin-own", files["chart"]["id"], files["chart"]["id"])
    check(answer["body"] == PNG and answer["headers"]["content-disposition"] == 'inline; filename="chart.png"', answer)


def taken_back_while_it_runs(base, files):
    """Each webhook is called, and while its run waits something it rests on changes. The
    respond step still finishes, so what refuses the file is the look at the reply."""
    report = files["report"]["id"]
    waiting = {"id": "pause", "kind": "wait", "wait_ms": WAIT_MS}

    def document(name, file_id=report, **trigger):
        made = workflow(name, [waiting, respond(content_type="file", file_id=file_id, headers={"X-Step": "wrote this"})])
        made["nodes"][0]["trigger"].update(trigger)
        return made

    def again(name, changed):
        call(base, "/api/workflows", method="POST", status=201,
             payload={"workflow": changed, "expected_revision": 1})

    def patch(name, **change):
        call(base, f"/api/triggers/{triggers[name]['id']}", method="PATCH", payload=change)

    changes = {
        "p182-w-same": None,
        # Saved again with nothing about the file changed: the file is still allowed.
        "p182-w-saved": lambda name: again(name, {**document(name), "name": "Another name"}),
        "p182-w-paused": lambda name: patch(name, enabled=False),
        "p182-w-moved": lambda name: patch(name, webhook_path="p182-w-elsewhere"),
        "p182-w-keyed": lambda name: patch(name, auth_env_var="P182_KEY"),
        "p182-w-deleted": lambda name: call(base, f"/api/triggers/{triggers[name]['id']}", method="DELETE", status=204),
        "p182-w-renamed": lambda name: again(name, document(name, files["notes"]["id"])),
        "p182-w-stepless": lambda name: again(name, workflow(name, [waiting, respond(template="no file any more")])),
        "p182-w-stricter": lambda name: again(name, document(name, secret_env="P182_KEY")),
    }
    triggers = {name: publish(base, document(name)) for name in changes}
    answers = {}

    def ask(name):
        answers[name] = hook(base, name)

    threads = [threading.Thread(target=ask, args=(name,)) for name in changes]
    for thread in threads:
        thread.start()
    # Every run is queued before anything is changed.
    deadline = time.time() + WAIT_MS / 1000
    while time.time() < deadline:
        queued = {run["workflow_id"] for run in call(base, "/api/runs/history?limit=40")}
        if set(changes) <= queued:
            break
        time.sleep(0.02)
    check(set(changes) <= queued, (sorted(set(changes) - queued)))
    for name, change in changes.items():
        if change:
            change(name)
    check(not answers, ("answered before everything was changed", sorted(answers)))
    for thread in threads:
        thread.join(40)
    for name in changes:
        answer = answers[name]
        if name in ("p182-w-same", "p182-w-saved"):
            check(answer["status"] == 200 and answer["body"] == PDF and answer["headers"]["x-step"] == "wrote this",
                  (name, answer["status"], answer["body"][:200]))
            continue
        run_id = is_file_withheld(answer, private=("quarterly", "report", report, "notes", "webhook"))
        # The step did name the file: the reply was refused, not the run.
        reply = step(call(base, f"/api/runs/{run_id}"))
        check(reply["state"] == "succeeded" and reply["output"]["webhook_response"]["file"]["id"] == report, (name, reply))


def refused_when_saved(base, files):
    report = files["report"]["id"]
    alone = "respond sent as a file takes file_id and no body: clear template and value_path"
    needs = "respond sent as a file needs file_id"
    elsewhere = "file_id and file_inline belong to a respond step sent as a file (content_type: file)"
    for count, (binding, reason) in enumerate([
        (dict(content_type="file"), needs),
        (dict(content_type="file", file_id=""), needs),
        (dict(content_type="file", file_inline=True), needs),
        (dict(content_type="file", file_id="x" * 65), needs),
        # The saved workflow names the file: nothing fills the id in when the step runs.
        (dict(content_type="file", file_id="{{input.file_id}}"), needs),
        (dict(content_type="file", file_id="file-{{input.n}}"), needs),
        (dict(content_type="file", file_id="{{vars.report}}"), needs),
        (dict(content_type="file", file_id=f" {report} "), needs),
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


def in_the_editor(binary):
    """The fields of the step, in a browser. Run with --browser."""
    with TemporaryDirectory() as tmp, launch(binary, Path(tmp) / "phase182-page.sqlite") as base:
        document = workflow("p182-page-fields", [respond(template="typed before")])
        document["name"] = "File reply review"
        for index, node in enumerate(document["nodes"]):
            node["position"] = {"x": 80 + 280 * index, "y": 160}
        publish(base, document)
        stored = upload(base, "report q3.pdf", PDF, "application/pdf")
        subprocess.run(
            ["node", str(Path(__file__).resolve().parent / "e2e" / "phase182_respond_file.cjs")],
            check=True, timeout=90,
            env={**os.environ, "REDDINGTON_REPLY_BASE": base, "REDDINGTON_REPLY_FILE": stored["id"]})
    print(json.dumps({"studio_phase182_respond_file_browser": "passed"}))


def main():
    binary = test_binary()
    if "--browser" in sys.argv:
        return in_the_editor(binary)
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
            taken_back_while_it_runs(base, files)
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
