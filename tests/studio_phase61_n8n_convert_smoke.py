"""The n8n converter through the real server: an exported workflow with a
webhook, expressions, a condition, an answer, a stop and list operations is
converted, saved, switched out of plan mode and then answers real calls the
way the export describes. Also cron lists and ranges, and what is never copied."""

import json
import sqlite3
import sys
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import fired, hook, wait_run

# Built at run time: no key-shaped literal lives in the repository.
KEY = "sk-" + "n8N9" * 6
SIGNING = "export-" + "s3C" * 8


def call(base, path, *, method="GET", payload=None, status=200):
    body = None if payload is None else json.dumps(payload).encode()
    headers = {"Content-Type": "application/json"} if body is not None else {}
    try:
        response = urlopen(Request(base + path, body, headers, method=method), timeout=40)
    except HTTPError as error:
        response = error
    with response:
        data = response.read()
        assert response.status == status, (method, path, response.status, status, data[:600])
        return json.loads(data) if data else None


def n8n(kind, name, parameters):
    return {"name": name, "type": f"n8n-nodes-base.{kind}", "typeVersion": 2, "position": [0, 0],
            "parameters": parameters}


def wires(*links):
    """(from, [[targets of output 0], [targets of output 1]])"""
    return {source: {"main": [[{"node": target, "type": "main", "index": 0} for target in output]
                              for output in outputs]} for source, outputs in links}


def compare(left, operation, right, kind="number"):
    return {"conditions": {"options": {"caseSensitive": True, "typeValidation": "strict"}, "combinator": "and",
                           "conditions": [{"id": "c1", "leftValue": left, "rightValue": right,
                                           "operator": {"type": kind, "operation": operation}}]}, "options": {}}


ORDER_INTAKE = {
    "name": "Order intake",
    "nodes": [
        n8n("webhook", "Order in", {"httpMethod": "POST", "path": "orders/intake", "responseMode": "responseNode"}),
        n8n("set", "Tag", {"assignments": {"assignments": [
            {"id": "a", "name": "source", "value": "n8n", "type": "string"},
            {"id": "b", "name": "label", "value": "=Order {{ $json.order.id }}", "type": "string"}]}, "options": {}}),
        n8n("if", "Has total", compare("={{ $json.order.total }}", "gt", 0)),
        n8n("respondToWebhook", "Created", {"respondWith": "json", "responseBody": "={{ $json.order }}", "options": {
            "responseCode": 201, "responseHeaders": {"entries": [
                {"name": "X-Label", "value": "={{ $json.label }}"}, {"name": "Set-Cookie", "value": "a=b"}]}}}),
        n8n("noOp", "Nothing", {}),
        n8n("sort", "Dearest first", {"sortFieldsUi": {"sortField": [{"fieldName": "price", "order": "descending"}]}}),
        n8n("limit", "Top one", {}),
        n8n("stopAndError", "No total", {"errorMessage": "=order {{ $json.order.id }} has no total"}),
        n8n("stickyNote", "Note", {"content": "## Orders"}),
        n8n("slack", "Tell the team", {"resource": "message"}),
    ],
    "connections": wires(
        ("Order in", [["Tag"]]),
        ("Tag", [["Has total"]]),
        ("Has total", [["Created"], ["No total"]]),
        ("Created", [["Nothing"]]),
        ("Nothing", [["Dearest first"]]),
        ("Dearest first", [["Top one"]]),
        ("Top one", [["Tell the team"]]),
    ),
}


def node(workflow, node_id):
    return next(item for item in workflow["nodes"] if item["id"] == node_id)


def edge(workflow, source, port, target):
    return any((item["from"], item["from_port"], item["to"]) == (source, port, target) for item in workflow["edges"])


def converts_and_runs(base):
    # A preview saves nothing.
    preview = call(base, "/api/integrations/n8n/convert", method="POST", payload={"workflow": ORDER_INTAKE})
    report, workflow = preview["report"], preview["workflow"]
    assert report["valid"] is True and "saved" not in preview, report
    call(base, "/api/workflows/order-intake", status=404)
    assert (report["source_nodes"], report["converted"], report["placeholders"], report["dropped"]) == (
        10, 7, 1, ["Note", "Nothing"]), report
    assert workflow["schema_version"] == 29 and workflow["permission_mode"] == "plan", workflow
    assert node(workflow, "order-in")["trigger"] == {
        "trigger_type": "webhook", "path": "orders/intake", "method": "POST", "response_mode": "respond_node"}
    assert node(workflow, "tag")["fields"] == {"source": "n8n"}
    assert node(workflow, "tag-2")["transform"] == {
        "operation": "template", "template": "Order {{input.order.id}}", "output_field": "label"}
    assert node(workflow, "has-total")["predicate"] == {"op": "gt", "path": ["order", "total"], "value": 0}
    assert node(workflow, "created")["transform"] == {
        "operation": "respond", "value_path": ["order"], "status_code": 201, "headers": {"X-Label": "{{input.label}}"}}
    assert node(workflow, "dearest-first")["transform"] == {
        "operation": "sort", "array_path": ["items"], "field": "price", "order": "desc"}
    assert node(workflow, "top-one")["transform"] == {
        "operation": "limit", "array_path": ["items"], "count": 1, "from": "first"}
    assert node(workflow, "no-total")["transform"] == {
        "operation": "stop_error", "template": "order {{input.order.id}} has no total"}
    assert node(workflow, "tell-the-team") == {"id": "tell-the-team", "kind": "set", "fields": {"converted_from": "slack"}}
    # Each output of the If keeps its branch, and the dropped no-op is looked through.
    for wire in [("order-in", "main", "tag"), ("tag", "main", "tag-2"), ("tag-2", "main", "has-total"),
                 ("has-total", "true", "created"), ("has-total", "false", "no-total"),
                 ("created", "main", "dearest-first"), ("dearest-first", "main", "top-one")]:
        assert edge(workflow, *wire), (wire, workflow["edges"])
    placeholders = [item["node"] for item in report["mapped"] if item["placeholder"]]
    assert placeholders == ["Tell the team"], report["mapped"]
    assert next(item for item in report["mapped"] if item["node"] == "Tag")["nodes"] == ["tag", "tag-2"]
    reasons = " | ".join(item["reason"] for item in report["pending"])
    for expected in ["`Set-Cookie` cannot be set", "point List path at the field", "under `webhook`",
                     "app node has no direct equivalent", "written by template steps"]:
        assert expected in reasons, (expected, reasons)

    # Saved as it was previewed, in plan mode.
    saved = call(base, "/api/integrations/n8n/convert", method="POST",
                 payload={"workflow": ORDER_INTAKE, "save": True, "workflow_id": "order-intake-n8n"})
    assert saved["saved"] == {"workflow_id": "order-intake-n8n", "revision": 1}, saved.get("saved")
    stored = call(base, "/api/workflows/order-intake-n8n")["workflow"]
    assert stored["nodes"] == workflow["nodes"] and stored["permission_mode"] == "plan", stored

    # After review the author takes it out of plan mode; then it answers real calls.
    stored["permission_mode"] = "full_access"
    call(base, "/api/workflows", method="POST", status=201, payload={"workflow": stored, "expected_revision": 1})
    registration = call(base, "/api/triggers/sync", method="POST",
                        payload={"workflow_id": stored["id"], "workflow": stored})["triggers"][0]
    order = {"id": "A-17", "total": 30}
    items = [{"sku": "a", "price": 5}, {"sku": "b", "price": 20}, {"sku": "c", "price": 12}]
    answer = hook(base, "orders/intake", {"order": order, "items": items})
    assert answer["status"] == 201 and json.loads(answer["body"]) == order, answer
    assert answer["headers"]["x-label"] == "Order A-17" and "set-cookie" not in answer["headers"], answer["headers"]
    event = fired(base, registration, 1)[0]
    run = wait_run(base, event["run_id"])
    assert run["state"] == "succeeded", run
    outputs = {step["node_id"]: step.get("output") or {} for step in run["steps"]}
    assert outputs["tag-2"]["label"] == "Order A-17" and outputs["tag-2"]["source"] == "n8n", outputs["tag-2"]
    assert outputs["top-one"]["items"] == [{"sku": "b", "price": 20}], outputs["top-one"]
    states = {step["node_id"]: step["state"] for step in run["steps"]}
    assert states["created"] == "succeeded" and states["no-total"] != "succeeded", states

    # The other output of the If: the run stops with the message the export wrote.
    refused = hook(base, "orders/intake", {"order": {"id": "A-18", "total": 0}, "items": items})
    body = json.loads(refused["body"])
    assert refused["status"] == 500 and body["code"] == "run_failed", refused
    stopped = call(base, f"/api/runs/{body['run_id']}")
    failures = {step["node_id"]: step["failure"] for step in stopped["steps"]}
    assert failures["no-total"] == "stopped: order A-18 has no total", failures
    assert {step["node_id"]: step["state"] for step in stopped["steps"]}["created"] != "succeeded"


def schedules(base):
    def scheduled(rule):
        export = {"name": "Nightly", "nodes": [n8n("scheduleTrigger", "Tick", {"rule": {"interval": [rule]}}),
                                               n8n("set", "Mark", {})],
                  "connections": wires(("Tick", [["Mark"]]))}
        done = call(base, "/api/integrations/n8n/convert", method="POST", payload={"workflow": export})
        assert done["report"]["valid"] is True, done["report"]
        return node(done["workflow"], "tick")["trigger"], done

    assert scheduled({"field": "weeks", "triggerAtDay": [1, 3], "triggerAtHour": 8, "triggerAtMinute": 5})[0] == {
        "trigger_type": "schedule", "schedule": "5 8 * * 1,3"}
    assert scheduled({"field": "cronExpression", "expression": "0 30 9 * * 1-5"})[0] == {
        "trigger_type": "schedule", "schedule": "30 9 * * 1-5"}
    assert scheduled({"field": "minutes", "minutesInterval": 10})[0]["schedule"] == "@every 10m"
    # Weekday names are read since Phase 78; what is not a schedule still becomes a manual trigger.
    trigger, done = scheduled({"field": "cronExpression", "expression": "0 9 * * MON-FRI"})
    assert trigger == {"trigger_type": "schedule", "schedule": "0 9 * * MON-FRI"}, trigger
    trigger, done = scheduled({"field": "cronExpression", "expression": "0 9 * * MON-FUNDAY"})
    assert trigger == {"trigger_type": "manual"}, trigger
    assert "could not be converted" in json.dumps(done["report"]["pending"])

    # The runtime itself now reads cron lists and ranges, and still refuses what it cannot read.
    def workflow(expression, workflow_id="p61-cron"):
        return {"schema_version": 26, "id": workflow_id, "name": workflow_id, "permission_mode": "full_access",
                "nodes": [{"id": "start", "kind": "trigger", "trigger": {"trigger_type": "schedule", "schedule": expression}},
                          {"id": "mark", "kind": "set", "fields": {"ran": True}}],
                "edges": [{"from": "start", "from_port": "main", "to": "mark", "to_port": "main"}]}

    document = workflow("0 9 * * 1-5")
    call(base, "/api/workflows", method="POST", status=201, payload={"workflow": document, "expected_revision": None})
    registration = call(base, "/api/triggers/sync", method="POST",
                        payload={"workflow_id": "p61-cron", "workflow": document})["triggers"][0]
    assert registration["schedule_expr"] == "0 9 * * 1-5", registration
    upcoming = registration["next_run_at"]
    moment = time.gmtime(upcoming / 1000)
    # Monday to Friday at 09:00 UTC, within the next three days.
    assert moment.tm_wday <= 4 and (moment.tm_hour, moment.tm_min) == (9, 0), moment
    assert 0 < upcoming - time.time() * 1000 <= 3 * 86_400_000 + 60_000, upcoming
    for refused in ["0 9 * * 1-8", "0 9 * * 5-1", "0 9 * * mon-fr", "5/10 * * * *", "0 9 * * 1,,3"]:
        call(base, "/api/workflows", method="POST", status=400,
             payload={"workflow": workflow(refused, "p61-cron-bad"), "expected_revision": None})


def nothing_secret_is_copied(base, database):
    export = {"name": "Signed call", "nodes": [
        n8n("manualTrigger", "Go", {}),
        n8n("set", "Keys", {"assignments": {"assignments": [
            {"name": "api_key", "value": KEY}, {"name": "region", "value": "eu"}]}}),
        n8n("crypto", "Sign", {"action": "hmac", "type": "SHA256", "value": "={{ $json.body }}", "secret": SIGNING}),
        n8n("httpRequest", "Send", {"method": "POST", "url": "https://api.example.com/v1/events", "sendHeaders": True,
                                    "headerParameters": {"parameters": [
                                        {"name": "Authorization", "value": f"Bearer {KEY}"},
                                        {"name": "X-Signature", "value": "={{ $json.data }}"},
                                        {"name": "X-Token", "value": SIGNING}]}}),
        n8n("webhook", "Second door", {"path": "x", "authentication": "headerAuth"})],
        "connections": wires(("Go", [["Keys"]]), ("Keys", [["Sign"]]), ("Sign", [["Send"]]))}
    done = call(base, "/api/integrations/n8n/convert", method="POST",
                payload={"workflow": export, "save": True, "workflow_id": "signed-call-n8n"})
    text = json.dumps(done)
    assert KEY not in text and SIGNING not in text, "a secret of the export was copied"
    workflow = done["workflow"]
    assert node(workflow, "keys")["fields"] == {"region": "eu"}
    assert node(workflow, "sign")["transform"]["key_env"] == "N8N_HMAC_KEY"
    assert node(workflow, "send")["http"]["headers"] == {"X-Signature": "{{input.data}}"}, node(workflow, "send")
    reasons = " | ".join(item["reason"] for item in done["report"]["pending"])
    for expected in ["HMAC secret was not copied", "shaped like a credential were not copied",
                     "a header that carries a credential", "additional trigger dropped"]:
        assert expected in reasons, (expected, reasons)
    stored = json.dumps(call(base, "/api/workflows/signed-call-n8n"))
    assert KEY not in stored and SIGNING not in stored
    for suffix in ("", "-wal"):
        path = Path(str(database) + suffix)
        if path.exists():
            data = path.read_bytes()
            assert KEY.encode() not in data and SIGNING.encode() not in data, path.name


def refusals(base):
    call(base, "/api/integrations/n8n/convert", method="POST", status=400, payload={"workflow": {"nodes": []}})
    many = {"nodes": [n8n("set", f"N{index}", {}) for index in range(201)]}
    call(base, "/api/integrations/n8n/convert", method="POST", status=400, payload={"workflow": many})
    # More nodes than a workflow holds: converted for review, never saved.
    large = {"nodes": [n8n("set", f"N{index}", {}) for index in range(120)]}
    preview = call(base, "/api/integrations/n8n/convert", method="POST", payload={"workflow": large})
    assert preview["report"]["valid"] is False and preview["report"]["validation_error"], preview["report"]
    call(base, "/api/integrations/n8n/convert", method="POST", status=400, payload={"workflow": large, "save": True})
    # Parameters of the wrong type are read as absent, not as an error.
    odd = {"nodes": [n8n("if", "A", {"conditions": "yes"}), n8n("switch", "B", {"rules": 3}),
                     n8n("set", "C", {"assignments": []}), n8n("webhook", "D", {"path": 7, "httpMethod": {}}),
                     n8n("scheduleTrigger", "E", {"rule": {"interval": "x"}}), n8n("dateTime", "F", {"operation": 1}),
                     n8n("httpRequest", "G", {"url": ["x"]}), {"name": "H"}, {"type": "n8n-nodes-base.set"}],
           "connections": {"A": {"main": "x"}, "B": {"main": [[{"node": 5}], "y"]}, "missing": 1}}
    done = call(base, "/api/integrations/n8n/convert", method="POST", payload={"workflow": odd})
    assert done["report"]["valid"] is True, done["report"]


def main():
    with TemporaryDirectory() as tmp:
        database = Path(tmp) / "phase61.sqlite"
        with launch(test_binary(), database) as base:
            converts_and_runs(base)
            schedules(base)
            nothing_secret_is_copied(base, database)
            refusals(base)
            health = call(base, "/api/system/health")
            assert health["node_kind_count"] == 28, health
        connection = sqlite3.connect(database)
        try:
            assert connection.execute("PRAGMA user_version").fetchone()[0] == 69
        finally:
            connection.close()
    print(json.dumps({"studio_phase61_n8n_convert": "passed"}))


if __name__ == "__main__":
    sys.exit(main())
