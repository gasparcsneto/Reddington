"""Published workflows as MCP tools, against a real server: `/mcp` serves
every published workflow of a workspace to a member of the Studio, and
`/mcp/{slug}` serves one to whoever holds its key. Each POST carries one
JSON-RPC message and is answered with one JSON message. A tool call runs
the workflow and returns its output; a run that is not over is named, and
read later with the `run_result` tool by a reference only its caller has."""

import json
import os
import re
import sqlite3
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import chain, transform
from studio_phase100_run_keep_time_smoke import in_files
from studio_phase107_api_keys_smoke import call, cli

APP_KEY = "p150-app-key-0f3c9a7e51d24b68"
OTHER_KEY = "p150-other-key-77aa10c2e9b3"
HEADERS = {"Content-Type": "application/json", "Accept": "application/json, text/event-stream"}
GREETER = chain("p150-greeter", [transform("label", operation="template", template="Hello, {{input.prompt}}!", output_field="reply")])
LOOKUP = chain("p150-lookup", [{"id": "found", "kind": "set", "fields": {"status": "shipped", "carrier": "post"}}])
FAILS = chain("p150-fails", [transform("stop", operation="stop_error", template="no such order {{input.prompt}}")])
SLOW = chain("p150-slow", [{"id": "pause", "kind": "wait", "wait_ms": 1500},
                           transform("label", operation="template", template="late {{input.prompt}}", output_field="reply")])
REVIEW = chain("p150-review", [{"id": "review", "kind": "human_input", "human_input": {
    "title": "Review", "instructions": "Check {{input.prompt}}", "require_decision": True, "on_reject": "continue",
    "fields": [{"key": "notes", "label": "Notes", "field_type": "textarea", "required": False}]}}])


def send(base, path, body, *, token=None, headers=None, method="POST"):
    """One HTTP exchange: status, headers and the body as JSON when it is JSON."""
    sent = {**HEADERS, **(headers or {})}
    if token:
        sent["Authorization"] = f"Bearer {token}"
    data = body if isinstance(body, (bytes, type(None))) else json.dumps(body).encode()
    try:
        response = urlopen(Request(base + path, data, sent, method=method), timeout=90)
    except HTTPError as error:
        response = error
    with response:
        raw = response.read()
        try:
            parsed = json.loads(raw) if raw else None
        except ValueError:
            parsed = raw.decode(errors="replace")
        return response.status, dict(response.headers), parsed


NEXT_ID = [0]


def rpc(base, path, method, params=None, *, token=None, status=200):
    """A request and its answer: the result, or the error object."""
    NEXT_ID[0] += 1
    message = {"jsonrpc": "2.0", "id": NEXT_ID[0], "method": method}
    if params is not None:
        message["params"] = params
    code, _, reply = send(base, path, message, token=token)
    assert code == status, (path, method, code, reply)
    if status != 200:
        return reply
    assert reply["jsonrpc"] == "2.0" and reply["id"] == NEXT_ID[0], reply
    assert ("result" in reply) != ("error" in reply), reply
    return reply.get("result", reply.get("error"))


def tool(base, path, name, arguments=None, *, token=None):
    params = {"name": name} if arguments is None else {"name": name, "arguments": arguments}
    return rpc(base, path, "tools/call", params, token=token)


def text_of(result):
    assert [block["type"] for block in result["content"]] == ["text"], result
    return result["content"][0]["text"]


def names(base, path, *, token=None):
    return [item["name"] for item in rpc(base, path, "tools/list", token=token)["tools"]]


def save(base, workflow, *, token=None, workspace=None):
    path = "/api/workflows" + (f"?workspace_id={workspace}" if workspace else "")
    return call(base, path, token=token, method="POST", status=201, payload={"workflow": workflow, "expected_revision": None})


def publish(base, workflow_id, slug, *, token=None, workspace=None, **more):
    path = f"/api/workflows/{workflow_id}/publish" + (f"?workspace_id={workspace}" if workspace else "")
    draft = {"slug": slug, "title": slug.replace("-", " ").title(), "description": "", "mode": "chat", "enabled": True, **more}
    return call(base, path, token=token, method="POST", status=201, payload=draft)


def without_sign_in(binary, tmp, report):
    database = Path(tmp) / "phase150.sqlite"
    with launch(binary, database) as base:
        # ---- Nothing published: the endpoint answers, with the result tool alone. ----
        assert names(base, "/mcp") == ["run_result"]

        for workflow in (GREETER, LOOKUP, FAILS, SLOW, REVIEW):
            save(base, workflow)
        publish(base, "p150-greeter", "greeter", description="Greets whoever is named.")
        publish(base, "p150-lookup", "order-lookup", mode="form", auth_env_var="P150_APP_KEY",
                input_schema={"fields": [{"name": "order", "label": "Order number", "type": "number"},
                                         {"name": "note", "required": False}]})
        publish(base, "p150-fails", "always-fails")
        publish(base, "p150-slow", "slow-answer")
        publish(base, "p150-review", "needs-review")

        # ---- The handshake. ----
        first = rpc(base, "/mcp", "initialize", {"protocolVersion": "2025-03-26", "capabilities": {},
                                                "clientInfo": {"name": "smoke", "version": "0"}})
        assert first["protocolVersion"] == "2025-03-26", first
        assert first["capabilities"] == {"tools": {"listChanged": False}}, first
        assert first["serverInfo"]["name"] == "reddington" and first["serverInfo"]["version"], first
        # A version this server does not answer: it names its newest instead.
        assert rpc(base, "/mcp", "initialize", {"protocolVersion": "2030-01-01"})["protocolVersion"] == "2025-11-25"
        # A notification and an answer get 202 and no body.
        for message in ({"jsonrpc": "2.0", "method": "notifications/initialized"},
                        {"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 1}},
                        {"jsonrpc": "2.0", "id": 9, "result": {}}):
            code, _, reply = send(base, "/mcp", message)
            assert (code, reply) == (202, None), (message, code, reply)
        assert rpc(base, "/mcp", "ping") == {}

        # ---- The tools: one per published workflow, named by its slug, and the result tool last. ----
        listed = rpc(base, "/mcp", "tools/list")["tools"]
        assert sorted(item["name"] for item in listed[:-1]) == ["always-fails", "greeter", "needs-review", "order-lookup", "slow-answer"]
        assert listed[-1]["name"] == "run_result" and listed[-1]["inputSchema"]["required"] == ["run_ref"], listed[-1]
        by_name = {item["name"]: item for item in listed}
        assert by_name["greeter"]["description"] == "Greets whoever is named." and by_name["greeter"]["title"] == "Greeter"
        assert by_name["greeter"]["inputSchema"] == {
            "type": "object", "required": ["prompt"],
            "properties": {"prompt": {"type": "string", "description": "What to send to the workflow."}}}, by_name["greeter"]
        assert by_name["order-lookup"]["inputSchema"] == {
            "type": "object", "required": ["order"],
            "properties": {"order": {"type": "number", "title": "Order number"}, "note": {"type": "string"}}}, by_name["order-lookup"]
        assert by_name["always-fails"]["description"] == 'Runs the published workflow "Always Fails".'
        assert APP_KEY not in json.dumps(listed) and "P150_APP_KEY" not in json.dumps(listed)

        # ---- Calls. ----
        hello = tool(base, "/mcp", "greeter", {"prompt": "Ada"})
        assert hello == {"content": [{"type": "text", "text": "Hello, Ada!"}], "isError": False}, hello
        # An object out is given as text and as data. A member of the Studio needs no key of the publication.
        found = tool(base, "/mcp", "order-lookup", {"order": 4711})
        assert found["isError"] is False, found
        assert found["structuredContent"]["status"] == "shipped" and found["structuredContent"]["carrier"] == "post", found
        assert json.loads(text_of(found)) == found["structuredContent"]
        # A run that fails is a failed tool, not a broken protocol.
        failed = tool(base, "/mcp", "always-fails", {"prompt": "17"})
        assert failed["isError"] is True and "ended in dead_letter" in text_of(failed), failed
        assert "run_ref" not in json.dumps(failed) and "mcp-" not in json.dumps(hello), failed
        # A call waits for its run.
        started = time.monotonic()
        late = tool(base, "/mcp", "slow-answer", {"prompt": "bird"})
        waited = time.monotonic() - started
        assert text_of(late) == "late bird" and 1.4 <= waited < 20, (late, waited)
        report["waited_for_a_slow_run_s"] = round(waited, 2)
        # A run that waits for a person is not waited out, and is not called a failure:
        # the answer names the run and gives the reference to read it by.
        started = time.monotonic()
        paused = tool(base, "/mcp", "needs-review", {"prompt": "the draft"})
        assert time.monotonic() - started < 15, time.monotonic() - started
        assert paused["isError"] is False and "waiting for a person" in text_of(paused) and "run_result" in text_of(paused), paused
        review_run, review_ref = paused["structuredContent"]["run_id"], paused["structuredContent"]["run_ref"]
        assert paused["structuredContent"] == {"run_id": review_run, "run_ref": review_ref, "state": "waiting_human", "finished": False}
        assert re.fullmatch(r"mcp-[0-9a-f]{32}", review_ref) and f'run_ref "{review_ref}"' in text_of(paused), paused
        again = tool(base, "/mcp", "run_result", {"run_ref": review_ref})
        assert again["isError"] is False and again["structuredContent"]["state"] == "waiting_human", again
        assert again["structuredContent"]["run_ref"] == review_ref and text_of(again) == f"Run {review_run} is waiting for a person to answer in the Studio. " \
            f'Do not call again: read its result with the run_result tool and run_ref "{review_ref}", once it has been answered.', again

        # ---- The result tool reads by the reference, and by nothing else. ----
        runs = {row[1]: row[0] for row in sqlite3.connect(database).execute(
            "SELECT id, workflow_id FROM runs WHERE trigger_source='mcp' ORDER BY id")}
        # A run's number counts up and anyone could try the next one: it is not accepted.
        for arguments in ({"run_id": runs["p150-greeter"]}, {"run_ref": str(runs["p150-greeter"])}, {"run_ref": review_ref.upper()},
                          {"run_ref": review_ref[:-1]}, {"run_ref": review_ref + "0"}, {}):
            assert rpc(base, "/mcp", "tools/call", {"name": "run_result", "arguments": arguments})["code"] == -32602, arguments
        # A well-formed reference nobody was given.
        nobody = tool(base, "/mcp", "run_result", {"run_ref": "mcp-" + "0" * 32})
        assert nobody == {"content": [{"type": "text", "text": "No run of a tool of this server has this run_ref."}], "isError": True}, nobody
        # A run started in the Studio is not read, even when its caller named it like a reference.
        forged = "mcp-" + "ab" * 16
        call(base, "/api/runs", method="POST", status=202,
             payload={"workflow_id": "p150-greeter", "input": {"prompt": "PRIVATE-MANUAL"}, "idempotency_key": forged})
        closed = tool(base, "/mcp", "run_result", {"run_ref": forged})
        assert closed == nobody and "PRIVATE" not in json.dumps(closed), closed
        # The endpoint of one publication does not read the run of another.
        assert tool(base, "/mcp/order-lookup", "run_result", {"run_ref": review_ref}, token=APP_KEY) == nobody
        # Once the person has answered, the same reference reads the output.
        task = next(item for item in call(base, "/api/human-tasks?status=pending") if item["run_id"] == review_run)
        call(base, f"/api/human-tasks/{task['id']}/respond", method="POST",
             payload={"decision": "approve", "values": {"notes": "fine"}, "comment": "ok"})
        deadline = time.monotonic() + 20
        while call(base, f"/api/runs/{review_run}")["state"] != "succeeded":
            assert time.monotonic() < deadline, call(base, f"/api/runs/{review_run}")["state"]
            time.sleep(0.1)
        answered = tool(base, "/mcp", "run_result", {"run_ref": review_ref})
        assert answered["isError"] is False and "run_ref" not in json.dumps(answered), answered
        assert "fine" in text_of(answered) or answered.get("structuredContent"), answered

        # ---- What is refused, and how. ----
        assert rpc(base, "/mcp", "tools/call", {"name": "nope", "arguments": {}}) == {"code": -32602, "message": "Unknown tool: nope"}
        for params in ({}, {"name": "greeter", "arguments": "Ada"}, {"name": 7}):
            assert rpc(base, "/mcp", "tools/call", params)["code"] == -32602, params
        for method in ("resources/list", "prompts/list", "completion/complete", "tools/unknown"):
            assert rpc(base, "/mcp", method)["code"] == -32601, method
        code, _, reply = send(base, "/mcp", b"{not json")
        assert code == 400 and reply["error"]["code"] == -32700 and reply["id"] is None, (code, reply)
        code, _, reply = send(base, "/mcp", [{"jsonrpc": "2.0", "id": 1, "method": "ping"}])
        assert code == 400 and reply["error"]["code"] == -32600 and "batches" in reply["error"]["message"], (code, reply)
        code, _, reply = send(base, "/mcp", {"id": 1, "method": "ping"})
        assert code == 400 and reply["error"]["code"] == -32600, (code, reply)
        # The version a client says it speaks, after the handshake.
        ping = {"jsonrpc": "2.0", "id": 1, "method": "ping"}
        for version, wanted in (("2025-11-25", 200), ("2025-06-18", 200), ("2025-03-26", 200), ("2024-11-05", 400), ("soon", 400)):
            code, _, reply = send(base, "/mcp", ping, headers={"MCP-Protocol-Version": version})
            assert code == wanted, (version, code, reply)
        # No stream and no session.
        for method in ("GET", "DELETE"):
            for path in ("/mcp", "/mcp/greeter"):
                code, headers, _ = send(base, path, None, method=method)
                assert code == 405 and headers.get("allow") == "POST", (method, path, code, headers)
        # A page of another site cannot reach the endpoint through a browser.
        code, _, reply = send(base, "/mcp", ping, headers={"Origin": "https://example.com"})
        assert code == 403, (code, reply)
        code, _, _ = send(base, "/mcp", {"jsonrpc": "2.0", "id": 1, "method": "ping", "params": {"pad": "x" * 70_000}})
        assert code == 413, code

        # ---- One workflow, for whoever holds its key. ----
        code, headers, reply = send(base, "/mcp/order-lookup", ping)
        assert code == 401 and headers.get("www-authenticate") == "Bearer" and reply["error"]["code"] == -32600, (code, headers, reply)
        for wrong in (OTHER_KEY, APP_KEY[:-1], ""):
            code, _, _ = send(base, "/mcp/order-lookup", ping, token=wrong or None)
            assert code == 401, wrong
        assert names(base, "/mcp/order-lookup", token=APP_KEY) == ["order-lookup", "run_result"]
        one = tool(base, "/mcp/order-lookup", "order-lookup", {"order": 12}, token=APP_KEY)
        assert one["isError"] is False and one["structuredContent"]["status"] == "shipped", one
        # It serves that workflow and its runs, and no other.
        assert rpc(base, "/mcp/order-lookup", "tools/call", {"name": "greeter", "arguments": {"prompt": "x"}}, token=APP_KEY)["code"] == -32602
        # A publication without a key answers anyone who can reach it.
        assert names(base, "/mcp/greeter") == ["greeter", "run_result"]
        assert text_of(tool(base, "/mcp/greeter", "greeter", {"prompt": "Lin"})) == "Hello, Lin!"
        assert send(base, "/mcp/not-published", ping)[0] == 404

        # ---- Another workspace has its own list. ----
        call(base, "/api/workspaces", method="POST", status=201, payload={"id": "p150-lab", "name": "Lab"})
        save(base, chain("p150-lab-flow", [transform("label", operation="template", template="lab {{input.prompt}}", output_field="reply")]),
             workspace="p150-lab")
        publish(base, "p150-lab-flow", "lab-answer", workspace="p150-lab")
        assert "lab-answer" not in names(base, "/mcp")
        assert names(base, "/mcp?workspace_id=p150-lab") == ["lab-answer", "run_result"]
        assert text_of(tool(base, "/mcp?workspace_id=p150-lab", "lab-answer", {"prompt": "rat"})) == "lab rat"
        assert rpc(base, "/mcp", "tools/call", {"name": "lab-answer", "arguments": {}})["code"] == -32602
        assert send(base, "/mcp?workspace_id=p150-none", ping)[0] == 404

        # ---- Taking a publication back takes the tool away. ----
        calls_before = call(base, "/api/workflows/p150-greeter/publish")["invocation_count"]
        assert calls_before == 2, calls_before
        code, _, _ = send(base, "/api/workflows/p150-greeter/publish", None, method="DELETE")
        assert code in (200, 204), code
        assert "greeter" not in names(base, "/mcp")
        assert send(base, "/mcp/greeter", ping)[0] == 404
        assert rpc(base, "/mcp", "tools/call", {"name": "greeter", "arguments": {"prompt": "x"}})["code"] == -32602
        # The runs of a publication taken back are no longer read through the endpoint.
        code, _, _ = send(base, "/api/workflows/p150-review/publish", None, method="DELETE")
        assert code in (200, 204), code
        assert tool(base, "/mcp", "run_result", {"run_ref": review_ref}) == nobody

        # ---- Each call is an ordinary run, marked with where it came from. ----
        view = call(base, f"/api/runs/{runs['p150-lookup']}")
        assert view["state"] == "succeeded" and view["input"]["order"] == 4711, view
        sources = dict(sqlite3.connect(database).execute("SELECT trigger_source, COUNT(*) FROM runs GROUP BY 1").fetchall())
        assert sources.get("mcp") == 8 and sources.get(None, 0) + sources.get("manual", 0) == 1, sources
        # Every one has a reference of its own.
        refs = [row[0] for row in sqlite3.connect(database).execute("SELECT idempotency_key FROM runs WHERE trigger_source='mcp'")]
        assert len(set(refs)) == 8 and all(re.fullmatch(r"mcp-[0-9a-f]{32}", ref) for ref in refs), refs
    # The key of a publication is named by its variable and stored nowhere.
    assert not in_files(database, APP_KEY)


def with_sign_in(binary, tmp, report):
    auth = Path(tmp) / "members.json"
    database = Path(tmp) / "phase150-members.sqlite"
    os.environ["REDDINGTON_AUTH_FILE"] = str(auth)
    try:
        olga = cli(binary, "auth-entry", "olga", "owner", "--write")["token"]
        builder = cli(binary, "api-key", "builder", "editor", "--write")["token"]
        reader = cli(binary, "api-key", "reader", "viewer", "--write")["token"]
        with launch(binary, database) as base:
            owner = call(base, "/api/session", method="POST", payload={"id": "olga", "token": olga})["token"]
            save(base, GREETER, token=owner)
            save(base, LOOKUP, token=owner)
            publish(base, "p150-greeter", "greeter", token=owner)
            publish(base, "p150-lookup", "order-lookup", token=owner, auth_env_var="P150_APP_KEY")
            ping = {"jsonrpc": "2.0", "id": 1, "method": "ping"}
            # The workspace endpoint is the Studio's: nobody, a wrong key and the key of a publication are refused.
            for token in (None, OTHER_KEY, APP_KEY, olga):
                assert send(base, "/mcp", ping, token=token)[0] == 401, token
            # A viewer reads; a tool call runs a workflow. Refused for every message.
            code, _, reply = send(base, "/mcp", ping, token=reader)
            assert code == 403 and "editor" in json.dumps(reply), (code, reply)
            assert send(base, "/mcp", {"jsonrpc": "2.0", "id": 1, "method": "tools/list"}, token=reader)[0] == 403
            # An editor's API key, or a person's session, lists and calls.
            for token in (builder, owner):
                assert sorted(names(base, "/mcp", token=token)) == ["greeter", "order-lookup", "run_result"]
            assert text_of(tool(base, "/mcp", "greeter", {"prompt": "Kim"}, token=builder)) == "Hello, Kim!"
            assert tool(base, "/mcp", "order-lookup", {"order": 3}, token=builder)["structuredContent"]["status"] == "shipped"
            # One publication is reached with its own key and no sign-in; a member's key is not that key.
            assert send(base, "/mcp/order-lookup", ping, token=builder)[0] == 401
            assert send(base, "/mcp/order-lookup", ping, token=owner)[0] == 401
            assert names(base, "/mcp/order-lookup", token=APP_KEY) == ["order-lookup", "run_result"]
            assert tool(base, "/mcp/order-lookup", "order-lookup", {"order": 5}, token=APP_KEY)["isError"] is False
            # One without a key is open to whoever reaches the server, as /api/run/{slug} is.
            assert text_of(tool(base, "/mcp/greeter", "greeter", {"prompt": "Bo"})) == "Hello, Bo!"
        for secret in (APP_KEY, builder, reader, olga):
            assert not in_files(database, secret)
        report["with_sign_in"] = "checked"
    finally:
        os.environ.pop("REDDINGTON_AUTH_FILE", None)


def main():
    binary = test_binary()
    report = {}
    saved = {name: os.environ.get(name) for name in ("P150_APP_KEY", "REDDINGTON_AUTH_FILE")}
    os.environ.pop("REDDINGTON_AUTH_FILE", None)
    os.environ["P150_APP_KEY"] = APP_KEY
    try:
        with TemporaryDirectory() as tmp:
            without_sign_in(binary, tmp, report)
        with TemporaryDirectory() as tmp:
            with_sign_in(binary, tmp, report)
    finally:
        for name, value in saved.items():
            if value is None:
                os.environ.pop(name, None)
            else:
                os.environ[name] = value
    print(json.dumps({"studio_phase150_mcp_server": "passed", **report}))


if __name__ == "__main__":
    main()
