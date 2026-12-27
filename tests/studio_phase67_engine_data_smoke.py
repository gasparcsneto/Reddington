"""Review fixes in the engine and its data: stopping, the store lock, loop templates, tables, inbound hosts."""
import base64
import http.client
import json
import os
import signal
import sqlite3
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import urlparse

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, publish, run_to_end, save, step, webhook

RETRY = {"max_retries": 0, "backoff_ms": 10}
PUBLIC_HOST = "hooks.example.test"
SPIN = (
    "end = datetime.datetime.now() + datetime.timedelta(seconds={seconds})\n"
    "spins = 0\n"
    "while datetime.datetime.now() < end:\n"
    "    spins += 1\n"
    "result = {{'spins': spins}}\n"
)
PROMPTS = []


class Recorder(BaseHTTPRequestHandler):
    """An OpenAI-compatible model that keeps the prompts it is sent."""

    def log_message(self, format, *args):
        return

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))) or b"{}")
        PROMPTS.append(json.dumps(request.get("messages", [])))
        if request.get("stream"):
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            frame = json.dumps({"choices": [{"delta": {"content": "read"}}]})
            self.wfile.write(f"data: {frame}\n\ndata: [DONE]\n\n".encode())
            self.wfile.flush()
            return
        body = json.dumps({"choices": [{"message": {"content": "read"}, "finish_reason": "stop"}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def raw(base, method, path, host=None, payload=None, origin=None):
    """One request with the Host header chosen by the caller."""
    target = urlparse(base)
    connection = http.client.HTTPConnection(target.hostname, target.port, timeout=30)
    try:
        connection.putrequest(method, path, skip_host=True)
        connection.putheader("Host", host or f"{target.hostname}:{target.port}")
        body = b"" if payload is None else json.dumps(payload).encode()
        if payload is not None:
            connection.putheader("Content-Type", "application/json")
        if origin:
            connection.putheader("Origin", origin)
        connection.putheader("Content-Length", str(len(body)))
        connection.endheaders()
        connection.send(body)
        response = connection.getresponse()
        return response.status, response.read()
    finally:
        connection.close()


def stopping(binary, tmp):
    # An open event stream never ends by itself. The server used to wait for
    # it for ever after SIGTERM; a container runtime then killed it.
    with launch(binary, Path(tmp) / "stop.sqlite", include_pid=True) as (base, pid):
        target = urlparse(base)
        stream = http.client.HTTPConnection(target.hostname, target.port, timeout=30)
        stream.request("GET", "/api/events/stream", headers={"Accept": "text/event-stream"})
        assert stream.getresponse().status == 200
        started = time.time()
        os.kill(pid, signal.SIGTERM)
        while time.time() - started < 9:
            status = Path(f"/proc/{pid}/stat")
            if not status.exists() or status.read_text().split()[2] == "Z":
                break
            time.sleep(0.05)
        waited = time.time() - started
        assert waited < 9, f"the server was still running {waited:.1f} s after SIGTERM"
        stream.close()
    return round(waited, 1)


def store_stays_free(base):
    # A script runs with the store free. It used to hold the one lock every
    # request waits on, for as long as it ran.
    save(base, chain("p67-code", [{"id": "crunch", "kind": "code", "retry": RETRY, "code": {
        "language": "python", "script": SPIN.format(seconds="1.5"), "timeout_ms": 5000}}]))
    each = {"id": "each", "kind": "loop", "retry": RETRY, "loop": {
        "items_path": "items", "item_var": "item", "mode": "sequential", "max_iterations": 5,
        "action_kind": "code", "continue_on_error": False,
        "code": {"language": "python", "script": SPIN.format(seconds="0.5"), "timeout_ms": 5000}}}
    save(base, chain("p67-loop-code", [each]))
    waits = {}
    for workflow_id, payload, node in (("p67-code", {}, "crunch"), ("p67-loop-code", {"items": [1, 2, 3]}, "each")):
        run_id = call(base, "/api/runs", method="POST", status=202,
                      payload={"workflow_id": workflow_id, "input": payload})["run_id"]
        worst, started = 0.0, time.time()
        while time.time() - started < 30:
            asked = time.time()
            run = call(base, f"/api/runs/{run_id}")
            worst = max(worst, time.time() - asked)
            if run["state"] in {"succeeded", "dead_letter", "cancelled"}:
                break
            time.sleep(0.02)
        assert run["state"] == "succeeded", run
        assert time.time() - started > 1.0, "the script did not take the time it was written to take"
        assert worst < 0.75, f"{workflow_id}: a request waited {worst:.2f} s while the script ran"
        waits[workflow_id] = round(worst, 2)
        output = step(run, node)["output"]
        if node == "each":
            assert output["processed"] == 3 and len(output["results"]) == 3, output
        else:
            assert output["result"]["spins"] > 0, output
    return waits


def loop_templates(base):
    # An item's text goes into the result as it is. It used to be pasted into
    # the template and rendered again, so an item could ask for a variable.
    call(base, "/api/variables", method="POST", status=201,
         payload={"id": "p67-region", "key": "REGION", "value": "eu-west", "description": "Phase 67"})
    each = {"id": "each", "kind": "loop", "retry": RETRY, "loop": {
        "items_path": "items", "item_var": "row", "mode": "sequential", "max_iterations": 5,
        "action_kind": "template", "continue_on_error": False,
        "template": "{{row.name}} #{{index}} of {{total}} in {{vars.REGION}}: {{row.name | upper}}"}}
    save(base, chain("p67-loop", [each]))
    run = run_to_end(base, "p67-loop", {"private": "kept out", "items": [
        {"name": "{{vars.REGION}} {{input.private}} {{total}}"}, {"name": "plain"}]})
    assert run["state"] == "succeeded", run
    results = step(run, "each")["output"]["results"]
    first, second = json.dumps(results[0]), json.dumps(results[1])
    assert "{{vars.REGION}} {{input.private}} {{total}} #0 of 2 in eu-west" in first, results
    assert "kept out" not in first, results
    assert "plain #1 of 2 in eu-west: PLAIN" in second, results


def webhook_query(base):
    registration = publish(base, chain("p67-hook", [{"id": "keep", "kind": "set", "fields": {"seen": "yes"}}],
                                       trigger=webhook("p67/orders")))
    status, _ = raw(base, "POST", "/api/webhooks/p67/orders?name=Jo%C3%A3o+Silva&city%20name=S%C3%A3o%20Paulo&bad=%zz",
                    payload={"order": 7})
    assert status in {200, 202}, status
    deadline = time.time() + 20
    while time.time() < deadline:
        events = call(base, f"/api/triggers/{registration['id']}/events")
        if events:
            break
        time.sleep(0.05)
    seen = json.dumps(events, ensure_ascii=False)
    assert "João Silva" in seen and "São Paulo" in seen and "%zz" in seen, seen
    assert "Jo%C3%A3o" not in seen, seen


def tables(base):
    table = call(base, "/api/tables", method="POST", status=201, payload={
        "workspace_id": "default", "name": "p67_orders", "description": "Phase 67",
        "columns": [{"name": "status", "type": "string"}, {"name": "customer", "type": "string"}]})
    for index in range(620):
        status = "old" if index < 600 else "new"
        row = {"status": status, "customer": f"c{index}"} if index != 619 else {"status": status}
        call(base, f"/api/tables/{table['id']}/rows", method="POST", status=201, payload={"row": row})

    def node(operation, **extra):
        return {"id": "orders", "kind": "data_table", "retry": RETRY,
                "data_table": {"table_name": "p67_orders", "operation": operation, "limit": 50, **extra}}

    # Counting sees every row, not the first 500.
    save(base, chain("p67-count", [node("count", filter_field="status", filter_value="old")]))
    counted = step(run_to_end(base, "p67-count", {}), "orders")["output"]
    assert counted["count"] == 600, counted["count"]

    # A filter value that resolves to nothing deletes nothing. It used to
    # match every row that lacked the column.
    save(base, chain("p67-delete-empty", [node("delete", filter_field="customer", filter_value="{{input.customer}}")]))
    run = run_to_end(base, "p67-delete-empty", {})
    assert run["state"] == "dead_letter", run
    assert call(base, "/api/tables?workspace_id=default")["tables"][0]["row_count"] == 620

    # Deleting removes every match; the output lists the first and counts all.
    save(base, chain("p67-delete", [node("delete", filter_field="status", filter_value="{{input.status}}")]))
    run = run_to_end(base, "p67-delete", {"status": "old"})
    assert run["state"] == "succeeded", run
    deleted = step(run, "orders")["output"]
    assert deleted["count"] == 600 and len(deleted["rows"]) == 50, (deleted["count"], len(deleted["rows"]))
    listed = call(base, "/api/tables?workspace_id=default")["tables"]
    assert next(item for item in listed if item["id"] == table["id"])["row_count"] == 20, listed


def files_stay_in_their_workspace(base, model):
    # A payload can name a file by id, and ids are not secrets: inside a step
    # only the run's own workspace is read.
    call(base, "/api/workspaces", method="POST", status=201, payload={"id": "p67-other", "name": "Other"})
    call(base, "/api/model-providers", method="POST", status=201, payload={
        "id": "p67-model", "name": "Phase 67 model", "kind": "openai_compatible", "classification": "standard",
        "locality": "local", "model_id": "stand-in", "base_url": model, "enabled": True})

    def upload(workspace, name, text):
        return call(base, f"/api/files/upload?workspace_id={workspace}", method="POST", payload={
            "workspace_id": workspace, "filename": name, "mime_type": "text/plain",
            "content_base64": base64.b64encode(text.encode()).decode()})["id"]

    mine = upload("default", "mine.txt", "the default workspace's own notes")
    theirs = upload("p67-other", "theirs.txt", "another workspace's confidential notes")
    save(base, chain("p67-read", [{"id": "ask", "kind": "llm", "retry": RETRY,
                                   "model": {"provider_id": "p67-model", "prompt": "Summarise the attachments."}}]))
    run = run_to_end(base, "p67-read", {"attachments": [mine, theirs]})
    assert run["state"] == "succeeded", run
    sent = PROMPTS[-1]
    assert "own notes" in sent, sent
    assert "confidential notes" not in sent and "theirs.txt" not in sent, sent


def inbound_hosts(binary, tmp):
    hook = chain("p67-public", [{"id": "keep", "kind": "set", "fields": {"seen": "yes"}}], trigger=webhook("p67/public"))
    # Without the setting, only this machine's own names are answered.
    with launch(binary, Path(tmp) / "local.sqlite") as base:
        publish(base, hook)
        assert raw(base, "POST", "/api/webhooks/p67/public", payload={})[0] in {200, 202}
        assert raw(base, "POST", "/api/webhooks/p67/public", host=PUBLIC_HOST, payload={})[0] == 403
    os.environ["REDDINGTON_PUBLIC_HOSTS"] = f"{PUBLIC_HOST}, Bot.Example.test"
    try:
        with launch(binary, Path(tmp) / "public.sqlite") as base:
            publish(base, hook)
            # The routes made for outside callers answer under a listed name...
            assert raw(base, "POST", "/api/webhooks/p67/public", host=PUBLIC_HOST, payload={})[0] in {200, 202}
            assert raw(base, "POST", "/api/webhooks/p67/public", host="bot.example.test:8443", payload={})[0] in {200, 202}
            assert raw(base, "GET", "/v1/models", host=PUBLIC_HOST)[0] != 403
            assert raw(base, "POST", "/api/channels/none/inbound", host=PUBLIC_HOST, payload={})[0] != 403
            # ...the Studio and its API do not...
            for path in ("/", "/editor.js", "/api/workflows", "/api/session", "/api/runs", "/api/channels"):
                assert raw(base, "GET", path, host=PUBLIC_HOST)[0] == 403, path
            assert raw(base, "POST", "/api/workflows", host=PUBLIC_HOST, payload={})[0] == 403
            # ...a name that is not listed gets nothing, and a page on another site cannot call in.
            assert raw(base, "POST", "/api/webhooks/p67/public", host="evil.example.test", payload={})[0] == 403
            assert raw(base, "POST", "/api/webhooks/p67/public", host=PUBLIC_HOST, payload={},
                       origin="https://evil.example.test")[0] == 403
            assert raw(base, "POST", "/api/webhooks/p67/public", host=PUBLIC_HOST, payload={},
                       origin=f"https://{PUBLIC_HOST}")[0] in {200, 202}
            # This machine's own names keep working.
            assert raw(base, "GET", "/api/workflows")[0] == 200
        # A value that is not a list of host names stops the start.
        for bad in ("https://hooks.example.test", "*.example.test", "hooks.example.test:443"):
            os.environ["REDDINGTON_PUBLIC_HOSTS"] = bad
            refused = subprocess.run([str(binary)], capture_output=True, text=True, timeout=30, env={
                **os.environ, "REDDINGTON_ADDR": "127.0.0.1:0", "REDDINGTON_DB": str(Path(tmp) / "bad.sqlite")})
            assert refused.returncode != 0 and "REDDINGTON_PUBLIC_HOSTS" in refused.stderr, (bad, refused)
    finally:
        os.environ.pop("REDDINGTON_PUBLIC_HOSTS", None)


def main():
    binary = test_binary()
    model = ThreadingHTTPServer(("127.0.0.1", 0), Recorder)
    threading.Thread(target=model.serve_forever, daemon=True).start()
    try:
        with TemporaryDirectory() as tmp:
            stopped_after = stopping(binary, tmp)
            database = Path(tmp) / "engine.sqlite"
            with launch(binary, database) as base:
                waits = store_stays_free(base)
                loop_templates(base)
                webhook_query(base)
                tables(base)
                files_stay_in_their_workspace(base, f"http://127.0.0.1:{model.server_address[1]}/v1")
            assert sqlite3.connect(database).execute("pragma user_version").fetchone()[0] == 66
            inbound_hosts(binary, tmp)
    finally:
        model.shutdown()
    print(json.dumps({"studio_phase67_engine_data": "passed", "stopped_after_s": stopped_after, "worst_wait_s": waits}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
