"""`GET /api/openapi.json` describes what the server answers, and this checks that it does.

Every operation in the document is called on a running server. Each answer has
to be a status the document lists for that operation, and its body has to fit
the schema the document gives for that status. Bodies that are sent are checked
against the document's request schemas first, so the examples a reader would
write from it are the ones the server takes.

The check is one way: what the document says is true of the server. The
document does not claim to list every route, and this does not check that.
"""
import json
import os
import secrets
import sys
import threading
import time
from http.client import HTTPConnection
from http.server import ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import urlparse

from server_harness import launch, test_binary
from studio_phase102_completion_stream_smoke import REPLY, Model
from studio_phase107_api_keys_smoke import cli

ROOT = Path(__file__).resolve().parents[1]
KEY = secrets.token_urlsafe(32)
METHODS = ("get", "post", "put", "patch", "delete")


class Document:
    """The OpenAPI document, with what was seen while calling its operations."""

    def __init__(self, document):
        self.document = document
        self.operations = {}
        for path, item in document["paths"].items():
            for method, operation in item.items():
                assert method in METHODS, (path, method)
                self.operations[operation["operationId"]] = (method.upper(), path, operation)
        self.seen = {name: set() for name in self.operations}

    def resolve(self, node):
        while isinstance(node, dict) and "$ref" in node:
            target = self.document
            for part in node["$ref"].removeprefix("#/").split("/"):
                target = target[part]
            node = target
        return node

    def fits(self, value, schema, where="body"):
        """Why `value` does not fit `schema`, or None. The part of JSON Schema the document uses."""
        schema = self.resolve(schema)
        if not schema:
            return None
        if "oneOf" in schema:
            return None if sum(self.fits(value, option, where) is None for option in schema["oneOf"]) == 1 else f"{where}: not exactly one of oneOf"
        kinds = schema.get("type")
        if kinds is not None:
            names = {"object": dict, "array": list, "string": str, "boolean": bool, "null": type(None)}
            ok = False
            for kind in ([kinds] if isinstance(kinds, str) else kinds):
                if kind == "integer":
                    ok |= isinstance(value, int) and not isinstance(value, bool)
                elif kind == "number":
                    ok |= isinstance(value, (int, float)) and not isinstance(value, bool)
                else:
                    ok |= isinstance(value, names[kind])
            if not ok:
                return f"{where}: {json.dumps(value)[:80]} is not {kinds}"
        if "enum" in schema and value not in schema["enum"]:
            return f"{where}: {value!r} is not one of {schema['enum']}"
        if isinstance(value, dict):
            for name in schema.get("required", []):
                if name not in value:
                    return f"{where}: {name} is missing"
            properties = schema.get("properties", {})
            for name, item in value.items():
                if name in properties:
                    why = self.fits(item, properties[name], f"{where}.{name}")
                    if why:
                        return why
                elif schema.get("additionalProperties") is False:
                    return f"{where}: {name} is not a field the document lists"
        if isinstance(value, list):
            if "maxItems" in schema and len(value) > schema["maxItems"]:
                return f"{where}: more than {schema['maxItems']} items"
            for at, item in enumerate(value):
                why = self.fits(item, schema.get("items", {}), f"{where}[{at}]")
                if why:
                    return why
        return None

    def call(self, base, name, *, path=None, query="", body=None, token=None, expect=None, raw=None):
        """Calls one operation and checks the answer against the document. Returns `(status, body)`."""
        method, template, operation = self.operations[name]
        target = template
        for key, value in (path or {}).items():
            assert "{" + key + "}" in target, (name, key)
            target = target.replace("{" + key + "}", str(value))
        assert "{" not in target, (name, target)
        # Every query parameter used is one the operation lists.
        listed = {self.resolve(item)["name"] for item in operation.get("parameters", []) if self.resolve(item)["in"] == "query"}
        for pair in filter(None, query.split("&")):
            assert pair.split("=")[0] in listed, (name, pair, listed)
        headers = {}
        payload = raw
        if body is not None:
            sent = self.resolve(operation["requestBody"])["content"]["application/json"]["schema"]
            if expect is None or expect < 400:
                why = self.fits(body, sent, "request")
                assert why is None, (name, why)
            payload = json.dumps(body).encode()
        if payload is not None:
            headers["Content-Type"] = "application/json"
        if token:
            headers["Authorization"] = f"Bearer {token}"
        address = urlparse(base)
        connection = HTTPConnection(address.hostname, address.port, timeout=60)
        try:
            connection.request(method, target + (f"?{query}" if query else ""), payload, headers)
            response = connection.getresponse()
            status, kind, data = response.status, response.getheader("Content-Type", "").split(";")[0], response.read()
        finally:
            connection.close()
        answers = operation["responses"]
        assert str(status) in answers, f"{name}: the document does not list status {status} ({data[:200]!r})"
        if expect is not None:
            assert status == expect, (name, status, expect, data[:300])
        content = self.resolve(answers[str(status)]).get("content")
        if content is None:
            assert not data, (name, status, data[:200])
            answer = None
        else:
            assert kind in content, f"{name} {status}: {kind} is not a content type the document lists ({sorted(content)})"
            answer = json.loads(data) if kind == "application/json" else data.decode()
            why = self.fits(answer, content[kind]["schema"])
            assert why is None, f"{name} {status}: {why}"
        self.seen[name].add(status)
        return status, answer


def workflow(provider):
    return {"schema_version": 29, "id": "p152-desk", "name": "Desk", "permission_mode": "full_access", "nodes": [
        {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
        {"id": "ask", "kind": "llm", "retry": {"max_retries": 0, "backoff_ms": 10},
         "model": {"provider_id": provider, "prompt": "{{input.prompt}}"}},
    ], "edges": [{"from": "start", "from_port": "main", "to": "ask", "to_port": "main"}]}


def finished(api, base, run_id, token=None):
    deadline = time.monotonic() + 30
    while True:
        _, run = api.call(base, "getRun", path={"id": run_id}, token=token, expect=200)
        if run["state"] in ("succeeded", "dead_letter", "cancelled"):
            return run
        assert time.monotonic() < deadline, run["state"]
        time.sleep(0.05)


def rpc(method, params=None, id_=1):
    message = {"jsonrpc": "2.0", "id": id_, "method": method}
    if params is not None:
        message["params"] = params
    return message


def model_provider(base, peer_url, token=None):
    """Not part of the document: a model for the workflow to call."""
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    connection = HTTPConnection(urlparse(base).hostname, urlparse(base).port, timeout=30)
    try:
        connection.request("POST", "/api/model-providers", json.dumps({
            "id": "p152-model", "name": "Phase 152 model", "kind": "openai_compatible", "classification": "standard",
            "locality": "local", "model_id": "stand-in", "base_url": f"{peer_url}/v1", "enabled": True}).encode(), headers)
        response = connection.getresponse()
        assert response.status == 201, (response.status, response.read()[:200])
    finally:
        connection.close()


def every_operation(api, base, peer_url):
    # The document served is the file of the repository.
    _, served = api.call(base, "openApiDocument", expect=200)
    assert served == json.loads((ROOT / "src" / "openapi.json").read_text()), "the served document is not src/openapi.json"

    model_provider(base, peer_url)

    # ---- Access and system ----
    _, access = api.call(base, "whoAmI", expect=200)
    assert access["auth_required"] is False and access["role"] == "owner", access
    api.call(base, "signIn", body={"id": "olga", "token": "x"}, expect=403)
    _, health = api.call(base, "systemHealth", expect=200)
    assert "llm" in health["node_kinds"], health["node_kinds"]
    _, metrics = api.call(base, "systemMetrics", expect=200)
    assert "# TYPE " in metrics, metrics[:200]
    _, diagnostics = api.call(base, "systemDiagnostics", expect=200)
    assert diagnostics["version"] == 1 and diagnostics["workflow_schema"] == health["schema_version"]

    # ---- Workflows ----
    document = workflow("p152-model")
    _, first = api.call(base, "saveWorkflow", body={"workflow": document, "expected_revision": None}, expect=201)
    assert first["revision"] == 1 and first["workflow"]["id"] == "p152-desk", first
    _, second = api.call(base, "saveWorkflow", body={"workflow": {**document, "name": "Desk two"}, "expected_revision": 1,
                                                    "version_note": "renamed"}, expect=201)
    assert second["revision"] == 2
    api.call(base, "saveWorkflow", body={"workflow": document, "expected_revision": 1}, expect=409)
    api.call(base, "saveWorkflow", body={"workflow": {**document, "nodes": []}, "expected_revision": 2}, expect=400)
    api.call(base, "saveWorkflow", query="workspace_id=p152-nowhere", body={"workflow": document, "expected_revision": 2}, expect=404)
    _, listed = api.call(base, "listWorkflows", expect=200)
    assert {"id": "p152-desk", "name": "Desk two", "revision": 2, "schema_version": 29} in listed, listed
    api.call(base, "listWorkflows", query="workspace_id=p152-nowhere", expect=404)
    _, newest = api.call(base, "getWorkflow", path={"id": "p152-desk"}, expect=200)
    assert newest["revision"] == 2 and newest["workflow"]["name"] == "Desk two"
    _, older = api.call(base, "getWorkflow", path={"id": "p152-desk"}, query="revision=1", expect=200)
    assert older["workflow"]["name"] == "Desk"
    api.call(base, "getWorkflow", path={"id": "p152-nobody"}, expect=404)
    api.call(base, "getWorkflow", path={"id": "p152-desk"}, query="revision=x", expect=400)

    # ---- Runs ----
    _, admitted = api.call(base, "startRun", body={"workflow_id": "p152-desk", "input": {"prompt": "Say it slowly."},
                                                   "idempotency_key": "p152-once"}, expect=202)
    assert admitted["reused"] is False and admitted["revision"] == 2
    _, again = api.call(base, "startRun", body={"workflow_id": "p152-desk", "input": {"prompt": "Say it slowly."},
                                                "idempotency_key": "p152-once"}, expect=200)
    assert again == {**admitted, "reused": True}, again
    api.call(base, "startRun", body={"workflow_id": "p152-desk", "input": {"prompt": "Something else."},
                                     "idempotency_key": "p152-once"}, expect=409)
    api.call(base, "startRun", body={"workflow_id": "p152-nobody"}, expect=404)
    api.call(base, "startRun", body={"workflow_id": "p152-desk", "idempotency_key": "not a key!"}, expect=400)
    run = finished(api, base, admitted["run_id"])
    assert run["state"] == "succeeded" and run["output"]["ask"]["reply"] == REPLY and run["revision"] == 2, run
    assert sorted(step["node_id"] for step in run["steps"]) == ["ask", "start"], run["steps"]
    api.call(base, "getRun", path={"id": 987654}, expect=404)
    _, page = api.call(base, "listRuns", path={"id": "p152-desk"}, expect=200)
    assert [item["id"] for item in page] == [admitted["run_id"]], page
    _, earlier = api.call(base, "listRuns", path={"id": "p152-desk"}, query=f"before={admitted['run_id']}", expect=200)
    assert earlier == []
    api.call(base, "listRuns", path={"id": "p152-desk"}, query="before=x", expect=400)
    _, events = api.call(base, "listRunEvents", path={"id": admitted["run_id"]}, expect=200)
    assert events and [event["sequence"] for event in events] == sorted(event["sequence"] for event in events), events
    _, later = api.call(base, "listRunEvents", path={"id": admitted["run_id"]}, query=f"after={events[-1]['sequence']}", expect=200)
    assert later == []
    api.call(base, "listRunEvents", path={"id": admitted["run_id"]}, query="after=x", expect=400)
    api.call(base, "listRunEvents", path={"id": 987654}, expect=404)
    _, replayed = api.call(base, "replayRun", path={"id": admitted["run_id"]}, expect=202)
    assert replayed["run_id"] != admitted["run_id"]
    assert finished(api, base, replayed["run_id"])["replay_of"] == admitted["run_id"]
    api.call(base, "replayRun", path={"id": 987654}, expect=404)
    # Several at once: each on its own, and one that is not there does not stop the other.
    _, many = api.call(base, "replayRuns", body={"run_ids": [admitted["run_id"], 987654]}, expect=200)
    assert [item["run_id"] for item in many["replayed"]] == [admitted["run_id"]], many
    assert [(item["run_id"], item["error"]) for item in many["refused"]] == [(987654, "not_found")], many
    assert finished(api, base, many["replayed"][0]["new_run_id"])["replay_of"] == admitted["run_id"]
    api.call(base, "replayRuns", body={"run_ids": []}, expect=400)
    # Cancel stops a run that is going, and refuses one that is over.
    _, slow = api.call(base, "startRun", body={"workflow_id": "p152-desk", "input": {"prompt": "Say it slowly."}}, expect=202)
    _, stopped = api.call(base, "cancelRun", path={"id": slow["run_id"]}, expect=200)
    assert stopped["state"] == "cancelled", stopped["state"]
    _, over = api.call(base, "cancelRun", path={"id": admitted["run_id"]}, expect=409)
    assert over["error"] == "conflict", over
    assert finished(api, base, admitted["run_id"])["state"] == "succeeded"
    api.call(base, "cancelRun", path={"id": 987654}, expect=404)
    # A wait is ended before its time by a call, once, and hands the call's body on.
    pause = {"schema_version": 29, "id": "p152-pause", "name": "Pause", "permission_mode": "full_access", "nodes": [
        {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
        {"id": "pause", "kind": "wait", "wait_ms": 600_000},
        {"id": "after", "kind": "set", "fields": {"went_on": True}},
    ], "edges": [{"from": "start", "from_port": "main", "to": "pause", "to_port": "main"},
                 {"from": "pause", "from_port": "main", "to": "after", "to_port": "main"}]}
    api.call(base, "saveWorkflow", body={"workflow": pause, "expected_revision": None}, expect=201)
    _, held = api.call(base, "startRun", body={"workflow_id": "p152-pause", "input": {"n": 1}}, expect=202)
    waiting = {"id": held["run_id"], "node_id": "pause"}
    deadline = time.monotonic() + 30
    while True:
        _, run = api.call(base, "getRun", path={"id": held["run_id"]}, expect=200)
        if any(step["node_id"] == "pause" and step["state"] == "sleeping" for step in run["steps"]):
            break
        assert time.monotonic() < deadline, run
        time.sleep(0.05)
    api.call(base, "resumeWait", path=waiting, raw=b"{", expect=400)
    api.call(base, "resumeWait", path={"id": 987654, "node_id": "pause"}, body={}, expect=404)
    api.call(base, "resumeWait", path=waiting, body={"from": "caller"}, expect=200)
    went = finished(api, base, held["run_id"])
    assert went["state"] == "succeeded" and went["output"]["after"]["resumed"]["body"] == {"from": "caller"}, went
    _, twice = api.call(base, "resumeWait", path=waiting, body={}, expect=409)
    assert twice["error"] == "conflict", twice

    # ---- Publications ----
    api.call(base, "getPublication", path={"id": "p152-desk"}, expect=404)
    _, made = api.call(base, "publishWorkflow", path={"id": "p152-desk"}, expect=201, body={
        "slug": "p152-desk", "title": "Desk", "description": "Answers slowly.", "mode": "chat",
        "input_schema": {"fields": [{"name": "prompt", "label": "Prompt", "type": "text", "required": True}]},
        "auth_env_var": "P152_PUBLICATION_KEY"})
    assert made["auth_required"] is True and made["auth_env_var"] == "P152_PUBLICATION_KEY" and KEY not in json.dumps(made), made
    _, changed = api.call(base, "publishWorkflow", path={"id": "p152-desk"}, expect=200,
                          body={"slug": "p152-desk", "title": "Front desk", "auth_env_var": "P152_PUBLICATION_KEY"})
    assert changed["title"] == "Front desk"
    api.call(base, "publishWorkflow", path={"id": "p152-desk"}, body={"slug": "Not A Slug", "title": "x"}, expect=400)
    api.call(base, "publishWorkflow", path={"id": "p152-nobody"}, body={"slug": "p152-nobody", "title": "x"}, expect=404)
    _, read = api.call(base, "getPublication", path={"id": "p152-desk"}, expect=200)
    assert read["slug"] == "p152-desk"
    _, published = api.call(base, "listPublications", expect=200)
    assert [item["slug"] for item in published] == ["p152-desk"], published
    api.call(base, "listPublications", query="workspace_id=p152-nowhere", expect=404)

    # ---- What a publication answers ----
    for token in (None, "wrong"):
        api.call(base, "runPublished", path={"slug": "p152-desk"}, body={"prompt": "Say it slowly."}, token=token, expect=401)
        api.call(base, "chatCompletion", body={"model": "p152-desk", "messages": [{"role": "user", "content": "Hi"}]}, token=token, expect=401)
        api.call(base, "createResponse", body={"model": "p152-desk", "input": "Hi"}, token=token, expect=401)
        api.call(base, "mcpPublication", path={"slug": "p152-desk"}, body=rpc("tools/list"), token=token, expect=401)
    _, ran = api.call(base, "runPublished", path={"slug": "p152-desk"}, body={"prompt": "Say it slowly."}, token=KEY, expect=200)
    assert ran["ok"] is True and ran["status"] == "succeeded" and ran["slug"] == "p152-desk", ran
    api.call(base, "runPublished", path={"slug": "p152-nobody"}, body={"prompt": "x"}, expect=404)
    _, text = api.call(base, "runPublished", path={"slug": "p152-desk"}, raw=b'"Say it slowly."', token=KEY, expect=200)
    assert text["ok"] is True and text["output"] == REPLY, text
    api.call(base, "runPublished", path={"slug": "p152-desk"}, body={"prompt": "x" * 40_000}, token=KEY, expect=400)
    _, models = api.call(base, "listModels", expect=200)
    assert [model["id"] for model in models["data"]] == ["reddington/p152-desk"], models
    _, chat = api.call(base, "chatCompletion", token=KEY, expect=200,
                       body={"model": "reddington/p152-desk", "messages": [{"role": "user", "content": "Say it slowly."}]})
    assert chat["choices"][0]["message"]["content"] == REPLY
    _, stream = api.call(base, "chatCompletion", token=KEY, expect=200, body={
        "model": "reddington/p152-desk", "stream": True, "messages": [{"role": "user", "content": "Say it slowly."}]})
    assert stream.rstrip().endswith("data: [DONE]") and "chat.completion.chunk" in stream, stream[-200:]
    api.call(base, "chatCompletion", token=KEY, body={"model": "p152-desk", "messages": []}, expect=400)
    api.call(base, "chatCompletion", body={"model": "p152-nobody", "messages": [{"role": "user", "content": "x"}]}, expect=404)
    _, failed = api.call(base, "chatCompletion", token=KEY, expect=502,
                         body={"model": "p152-desk", "messages": [{"role": "user", "content": "BROKEN"}]})
    assert failed["error"]["code"] == "run_failed"
    _, response = api.call(base, "createResponse", token=KEY, expect=200,
                           body={"model": "reddington/p152-desk", "input": "Say it slowly.", "instructions": "Slowly."})
    assert response["output"][0]["content"][0]["text"] == REPLY and response["status"] == "completed"
    _, typed = api.call(base, "createResponse", token=KEY, expect=200, body={
        "model": "p152-desk", "stream": True, "input": [{"role": "user", "content": [{"type": "input_text", "text": "Say it slowly."}]}]})
    assert "event: response.completed" in typed and "[DONE]" not in typed, typed[-300:]
    api.call(base, "createResponse", token=KEY, body={"model": "p152-desk", "input": "x", "tools": [{"type": "web_search"}]}, expect=400)
    api.call(base, "createResponse", body={"model": "p152-nobody", "input": "x"}, expect=404)
    api.call(base, "createResponse", token=KEY, body={"model": "p152-desk", "input": "BROKEN"}, expect=502)

    # ---- MCP ----
    for name, where, token in (("mcpWorkspace", None, None), ("mcpPublication", {"slug": "p152-desk"}, KEY)):
        _, hello = api.call(base, name, path=where, token=token, expect=200,
                            body=rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}))
        assert hello["result"]["protocolVersion"] == "2025-06-18", hello
        api.call(base, name, path=where, token=token, body={"jsonrpc": "2.0", "method": "notifications/initialized"}, expect=202)
        _, tools = api.call(base, name, path=where, token=token, body=rpc("tools/list"), expect=200)
        assert [tool["name"] for tool in tools["result"]["tools"]] == ["p152-desk", "run_result"], tools
        _, said = api.call(base, name, path=where, token=token, expect=200,
                           body=rpc("tools/call", {"name": "p152-desk", "arguments": {"prompt": "Say it slowly."}}))
        assert said["result"]["content"][0]["text"] == REPLY and said["result"]["isError"] is False, said
        _, unknown = api.call(base, name, path=where, token=token, body=rpc("resources/list"), expect=200)
        assert unknown["error"]["code"] == -32601, unknown
        api.call(base, name, path=where, token=token, raw=b"[]", expect=400)
    api.call(base, "mcpPublication", path={"slug": "p152-nobody"}, body=rpc("tools/list"), expect=404)
    api.call(base, "mcpWorkspace", query="workspace_id=p152-nowhere", body=rpc("tools/list"), expect=404)

    # Taken back: the endpoints stop answering, the publication is kept, disabled.
    api.call(base, "unpublishWorkflow", path={"id": "p152-desk"}, expect=204)
    api.call(base, "unpublishWorkflow", path={"id": "p152-desk"}, expect=204)
    api.call(base, "unpublishWorkflow", path={"id": "p152-never"}, expect=404)
    api.call(base, "unpublishWorkflow", path={"id": "not.an.id"}, expect=400)
    _, kept = api.call(base, "getPublication", path={"id": "p152-desk"}, expect=200)
    assert kept["enabled"] is False and kept["slug"] == "p152-desk", kept
    api.call(base, "runPublished", path={"slug": "p152-desk"}, body={"prompt": "x"}, token=KEY, expect=404)
    _, none = api.call(base, "listPublications", expect=200)
    assert none == [], none


def check_wait_webhook_contract(api, base, owner, reader):
    from studio_phase226_signal_wait_smoke import signal_flow
    from studio_phase236_wait_webhook_smoke import issue, until

    workflow_id = "p152-signal"
    api.call(base, "saveWorkflow", token=owner, body={"workflow": signal_flow(workflow_id)}, expect=201)
    _, admitted = api.call(base, "startRun", token=owner, body={"workflow_id": workflow_id}, expect=202)
    run = admitted["run_id"]
    until(base, run, owner, "sleeping")
    path = {"id": run, "node_id": "pause"}
    token, digest = issue()
    grant = {"workspace_id": "default", "verifier": digest, "ttl_ms": 30_000}
    revoke = {"workspace_id": "default"}
    api.call(base, "grantWaitWebhook", path=path, token=reader, body=grant, expect=403)
    api.call(base, "revokeWaitWebhook", path=path, token=reader, body=revoke, expect=403)
    api.call(base, "grantWaitWebhook", path=path, token=owner, body={**grant, "verifier": "fixture"}, expect=400)
    api.call(base, "grantWaitWebhook", path=path, token=owner, body=grant, expect=201)
    api.call(base, "grantWaitWebhook", path=path, token=owner, body=grant, expect=409)
    api.call(base, "revokeWaitWebhook", path=path, token=owner, body=revoke, expect=204)
    api.call(base, "revokeWaitWebhook", path=path, token=owner, body=revoke, expect=404)
    api.call(base, "deliverWaitWebhook", path=path, token=token, body={}, expect=401)
    token, digest = issue()
    api.call(base, "grantWaitWebhook", path=path, token=owner, body={**grant, "verifier": digest}, expect=201)
    api.call(base, "deliverWaitWebhook", path=path, token=token, raw=b'{"a":1,"a":2}', expect=400)
    api.call(base, "deliverWaitWebhook", path=path, token=token, raw=b'{}' + b' ' * (60 * 1024), expect=413)
    api.call(base, "deliverWaitWebhook", path=path, token=token, body={"value": 7}, expect=204)

    for status in (200, 202):
        _, admitted = api.call(base, "startRun", token=owner, body={"workflow_id": workflow_id}, expect=202)
        run = admitted["run_id"]
        until(base, run, owner, "sleeping")
        path = {"id": run, "node_id": "pause"}
        token, verifier = issue()
        acknowledgement = {"configured_status": status}
        api.call(base, "grantWaitWebhook", path=path, token=owner, expect=201, body={
            **grant, "verifier": verifier, "response": {"status": status, "body": acknowledgement},
        })
        _, response = api.call(base, "deliverWaitWebhook", path=path, token=token, body={"value": 7}, expect=status)
        assert response == acknowledgement, (status, response)
        api.call(base, "deliverWaitWebhook", path=path, token=token, body={}, expect=401)


def with_sign_in(api, binary, tmp, peer_url):
    auth = Path(tmp) / "members.json"
    os.environ["REDDINGTON_AUTH_FILE"] = str(auth)
    os.environ["REDDINGTON_WORKFLOW_WEBHOOKS"] = "local"
    try:
        olga = cli(binary, "auth-entry", "olga", "owner", "--write")["token"]
        builder = cli(binary, "api-key", "builder", "editor", "--write")["token"]
        reader = cli(binary, "api-key", "reader", "viewer", "--write")["token"]
        with launch(binary, Path(tmp) / "members.sqlite") as base:
            # Without a token: every operation that names the studio's key is refused the same way.
            studio = [name for name, (_, _, operation) in api.operations.items() if operation["security"] == [{"studio": []}]]
            assert len(studio) >= 15, studio
            for name in studio:
                method, template, operation = api.operations[name]
                path = {"id": 1 if "/api/runs/" in template else "p152-desk"} if "{id}" in template else None
                if path is not None and "{node_id}" in template:
                    path["node_id"] = "pause"
                body = {} if "requestBody" in operation else None
                api.call(base, name, path=path, body=body, expect=401)
                api.call(base, name, path=path, body=body, token="not-a-token", expect=401)
            # Signing in gives the token the document says, and it works.
            api.call(base, "signIn", body={"id": "olga", "token": "wrong"}, expect=401)
            _, session = api.call(base, "signIn", body={"id": "olga", "token": olga}, expect=200)
            assert session["studio_role"] == "owner" and session["expires_in"] == 1800, session
            owner = session["token"]
            _, access = api.call(base, "whoAmI", token=owner, expect=200)
            assert access["auth_required"] is True and access["can"] == {"read": True, "edit": True, "admin": True}, access
            # A viewer reads, the document included, and may not write.
            _, viewer = api.call(base, "whoAmI", token=reader, expect=200)
            assert viewer["role"] == "viewer" and viewer["can"]["edit"] is False
            api.call(base, "openApiDocument", token=reader, expect=200)
            api.call(base, "listWorkflows", token=reader, expect=200)
            api.call(base, "systemHealth", token=reader, expect=200)
            api.call(base, "systemDiagnostics", token=reader, expect=403)
            api.call(base, "systemDiagnostics", token=owner, expect=200)
            check_wait_webhook_contract(api, base, owner, reader)
            model_provider(base, peer_url, owner)
            document = workflow("p152-model")
            api.call(base, "saveWorkflow", token=reader, body={"workflow": document, "expected_revision": None}, expect=403)
            api.call(base, "startRun", token=reader, body={"workflow_id": "p152-desk"}, expect=403)
            api.call(base, "mcpWorkspace", token=reader, body=rpc("tools/list"), expect=403)
            # An editor's API key saves and runs.
            api.call(base, "saveWorkflow", token=builder, body={"workflow": document, "expected_revision": None}, expect=201)
            _, admitted = api.call(base, "startRun", token=builder, body={"workflow_id": "p152-desk", "input": {"prompt": "x"}}, expect=202)
            api.call(base, "getRun", path={"id": admitted["run_id"]}, token=reader, expect=200)
            api.call(base, "cancelRun", path={"id": admitted["run_id"]}, token=reader, expect=403)
            api.call(base, "replayRuns", token=reader, body={"run_ids": [admitted["run_id"]]}, expect=403)
            api.call(base, "resumeWait", path={"id": admitted["run_id"], "node_id": "ask"}, token=reader, body={}, expect=403)
            api.call(base, "cancelRun", path={"id": admitted["run_id"]}, token=builder, expect=200)
            # Publishing is the owner's: it opens the workflow to callers outside the Studio.
            for token in (reader, builder):
                api.call(base, "publishWorkflow", path={"id": "p152-desk"}, token=token, body={"slug": "p152-desk", "title": "Desk"}, expect=403)
            api.call(base, "publishWorkflow", path={"id": "p152-desk"}, token=owner, body={"slug": "p152-desk", "title": "Desk"}, expect=201)
            _, read = api.call(base, "getPublication", path={"id": "p152-desk"}, token=reader, expect=200)
            assert read["slug"] == "p152-desk"
            api.call(base, "listPublications", token=reader, expect=200)
            # A published endpoint needs no member: this publication has no key.
            _, models = api.call(base, "listModels", expect=200)
            assert [model["id"] for model in models["data"]] == ["reddington/p152-desk"]
            api.call(base, "mcpPublication", path={"slug": "p152-desk"}, body=rpc("tools/list"), expect=200)
            for token in (reader, builder):
                api.call(base, "unpublishWorkflow", path={"id": "p152-desk"}, token=token, expect=403)
            api.call(base, "unpublishWorkflow", path={"id": "p152-desk"}, token=owner, expect=204)
    finally:
        os.environ.pop("REDDINGTON_AUTH_FILE", None)
        os.environ.pop("REDDINGTON_WORKFLOW_WEBHOOKS", None)


def main():
    saved = {name: os.environ.get(name) for name in ("P152_PUBLICATION_KEY", "REDDINGTON_AUTH_FILE", "REDDINGTON_WORKFLOW_WEBHOOKS")}
    os.environ.pop("REDDINGTON_AUTH_FILE", None)
    os.environ.pop("REDDINGTON_WORKFLOW_WEBHOOKS", None)
    os.environ["P152_PUBLICATION_KEY"] = KEY
    api = Document(json.loads((ROOT / "src" / "openapi.json").read_text()))
    peer = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=peer.serve_forever, daemon=True).start()
    peer_url = f"http://127.0.0.1:{peer.server_address[1]}"
    binary = test_binary()
    try:
        with TemporaryDirectory() as tmp:
            with launch(binary, Path(tmp) / "openapi.sqlite") as base:
                every_operation(api, base, peer_url)
            with_sign_in(api, binary, tmp, peer_url)
    finally:
        peer.shutdown()
        for name, value in saved.items():
            if value is None:
                os.environ.pop(name, None)
            else:
                os.environ[name] = value
    # Every operation was called and answered well at least once, and every status the
    # document lists was seen, apart from the ones named here with why.
    not_provoked = {
        ("startRun", "429"), ("replayRun", "429"), ("runPublished", "429"), ("chatCompletion", "429"), ("createResponse", "429"),  # a full queue
        ("runPublished", "409"), ("chatCompletion", "409"), ("createResponse", "409"), ("publishWorkflow", "409"),  # the test gate
        ("replayRun", "409"),  # a run past its keep time
        ("chatCompletion", "504"), ("createResponse", "504"),  # a run longer than the wait
        # A member whose role is a profile and no role of the Studio.
        ("listRuns", "403"), ("getWorkflow", "403"), ("getRun", "403"), ("listRunEvents", "403"), ("replayRun", "403"),
        ("getPublication", "403"), ("listPublications", "403"), ("systemMetrics", "403"), ("whoAmI", "403"),
        ("openApiDocument", "403"), ("systemHealth", "403"), ("listWorkflows", "403"),
    }
    missing = []
    for name, (_, _, operation) in api.operations.items():
        assert any(status < 300 for status in api.seen[name]), f"{name} was never answered well"
        for status in operation["responses"]:
            if int(status) not in api.seen[name] and (name, status) not in not_provoked:
                missing.append((name, status))
    assert not missing, f"listed in the document and never seen: {missing}"
    stale = sorted((name, status) for name, status in not_provoked if int(status) in api.seen[name])
    assert not stale, f"said to be unprovoked, yet seen: {stale}"
    seen = sum(len(statuses) for statuses in api.seen.values())
    listed = sum(len(operation["responses"]) for _, _, operation in api.operations.values())
    print(json.dumps({"studio_phase152_openapi": "passed", "operations": len(api.operations),
                      "answers_listed": listed, "answers_seen": seen, "not_provoked": len(not_provoked)}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
