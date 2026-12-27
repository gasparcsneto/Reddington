"""The security findings of the whole-codebase review, checked through the
real server: the code node's sandbox, credentials and redirects, addresses a
workflow may not reach, the workspace a request acts on, credentials in an
imported n8n workflow, and half an answer from a model."""

import json
import os
import sqlite3
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step

CANARY_ENV = "P64_CANARY"
CANARY = "canary-" + "64" * 8
TOKEN_ENV = "P64_SITE_TOKEN"
TOKEN = "site-" + "t0k" * 6
SEEN = {"first": [], "same": [], "other": []}


class Site(BaseHTTPRequestHandler):
    """A site that redirects, and one that is redirected to."""

    def log_message(self, format, *args):
        return

    def do_GET(self):
        auth = self.headers.get("Authorization")
        if self.path.startswith("/to-other"):
            SEEN["first"].append(auth)
            self.send_response(302)
            self.send_header("Location", f"http://127.0.0.1:{self.server.other_port}/landing")
            self.end_headers()
            return
        if self.path.startswith("/to-same"):
            SEEN["first"].append(auth)
            self.send_response(302)
            self.send_header("Location", "/landing")
            self.end_headers()
            return
        SEEN["other" if self.server.is_other else "same"].append(auth)
        body = b"<html><body><article><h1>Landing</h1><p>Reached the page.</p></article></body></html>"
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


class Provider(BaseHTTPRequestHandler):
    """An OpenAI-compatible endpoint whose models end their answers differently."""

    def log_message(self, format, *args):
        return

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))) or b"{}")
        model = str(request.get("model", ""))
        if model == "moved":
            self.server.seen_auth.append(self.headers.get("Authorization"))
            self.send_response(307)
            self.send_header("Location", f"http://127.0.0.1:{self.server.other_port}/v1/chat/completions")
            self.end_headers()
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()

        def send(frame):
            self.wfile.write(f"data: {frame}\n\n".encode())
            self.wfile.flush()

        for word in ("half ", "an ", "answer"):
            send(json.dumps({"choices": [{"delta": {"content": word}}]}))
        if model == "whole":
            send(json.dumps({"choices": [{"delta": {}, "finish_reason": "stop"}]}))
            send("[DONE]")
        elif model == "breaks":
            send(json.dumps({"error": {"message": "overloaded", "type": "server_error"}}))
        # "cut": the stream just ends.


def serve(handler):
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler)
    server.is_other = False
    server.other_port = 0
    server.seen_auth = []
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def code(base, script):
    return call(base, "/api/nodes/code/test", method="POST", payload={"script": script, "input": {"a": 1}})


def sandbox(base):
    escapes = [
        'result = {"k": list(json.codecs.sys.modules["os"].environ.items())}',
        'result = {"k": "{0.__globals__}".format(print)}',
        'template = "{0.__globals__}"\nresult = {"k": template.format(print)}',
        'import collections\nresult = {"k": str(collections._sys.modules["os"].environ)}',
        'g = (g.gi_frame.f_back.f_back.f_globals for _ in [1])\nresult = {"k": str(list(g))}',
        'result = {"k": str(int.mro())}',
        'def f():\n    pass\nmatch f:\n    case object(__globals__=g):\n        result = {"k": str(g)}',
    ]
    for script in escapes:
        reply = code(base, script)
        assert reply["ok"] is False, (script, reply)
        assert CANARY not in json.dumps(reply), script
    # What a script is for still works, dates included.
    reply = code(base, (
        'import statistics, collections\n'
        'P = collections.namedtuple("P", "a b")\n'
        'result = {"mean": statistics.mean([1, 2, 3]), "year": datetime.datetime(2026, 1, 2).strftime("%Y"),\n'
        '          "parsed": datetime.datetime.strptime("2026-03-04", "%Y-%m-%d").isoformat(),\n'
        '          "text": "{} of {total}".format(1, total=3), "p": P(1, 2)._asdict(), "n": len(input)}'))
    assert reply["ok"] is True, reply
    assert reply["result"] == {"mean": 2, "year": "2026", "parsed": "2026-03-04T00:00:00",
                               "text": "1 of 3", "p": {"a": 1, "b": 2}, "n": 1}, reply
    # And as a node in a run.
    node = {"id": "calc", "kind": "code", "code": {"script": 'result = {"sum": sum([1, 2, 3])}', "timeout_ms": 2000}}
    save(base, chain("p64-code", [node], schema=21))
    run = run_to_end(base, "p64-code", {})
    assert run["state"] == "succeeded" and step(run, "calc")["output"]["result"] == {"sum": 6}, run


def redirects(base, site, other):
    call(base, "/api/credentials", method="POST", status=201, payload={
        "id": "p64-site", "name": "Site", "kind": "bearer_token", "env_var_name": TOKEN_ENV,
        "base_url": f"http://127.0.0.1:{site.server_port}"})
    # The node editor's Test sends the profile it has selected.
    for path, landed in (("/to-same", "same"), ("/to-other", "other")):
        reply = call(base, "/api/nodes/web_extract/test", method="POST", timeout=60, payload={
            "url": f"http://127.0.0.1:{site.server_port}{path}", "mode": "text", "credential_profile_id": "p64-site"})
        assert reply.get("ok") is True and "Reached the page" in json.dumps(reply), reply
        assert TOKEN not in json.dumps(reply)
        assert SEEN[landed], (path, SEEN)
    assert SEEN["first"] == [f"Bearer {TOKEN}", f"Bearer {TOKEN}"], SEEN
    assert SEEN["same"] == [f"Bearer {TOKEN}"], SEEN
    # The other site is reached, without the first one's key.
    assert SEEN["other"] == [None], SEEN


def addresses(base):
    for index, host in enumerate(("100.100.100.200", "[::ffff:127.0.0.1]", "[64:ff9b::a9fe:a9fe]", "169.254.169.254")):
        node = {"id": "fetch", "kind": "http", "http": {"method": "GET", "url": f"http://{host}/latest", "timeout_ms": 2000}}
        # Refused when the workflow is saved, or when the step runs: never fetched.
        request = Request(base + "/api/workflows", json.dumps(
            {"workflow": chain(f"p64-addr-{index}", [node], schema=21), "expected_revision": None}).encode(),
            {"Content-Type": "application/json"}, method="POST")
        try:
            with urlopen(request, timeout=40) as response:
                saved = json.loads(response.read())
        except HTTPError as error:
            assert error.code == 400 and b"private" in error.read(), host
            continue
        assert saved["revision"] == 1, saved
        run = run_to_end(base, f"p64-addr-{index}", {})
        assert run["state"] != "succeeded", (host, run)


def workspace_in_the_address(base):
    call(base, "/api/workspaces", method="POST", status=201, payload={"id": "p64-acme", "name": "Acme"})
    made = call(base, "/api/tables?workspace_id=p64-acme", method="POST", status=201,
                payload={"name": "leads", "description": "", "columns": [{"name": "email", "type": "string"}]})
    assert made["workspace_id"] == "p64-acme", made
    assert [item["name"] for item in call(base, "/api/tables?workspace_id=p64-acme")["tables"]] == ["leads"]
    assert not call(base, "/api/tables")["tables"]

    # A cache entry in each workspace; clearing one leaves the other.
    for workspace in ("default", "p64-acme"):
        reply = call(base, f"/api/nodes/cache/test?workspace_id={workspace}", method="POST",
                     payload={"apply": True, "mode": "set", "namespace": "p64", "key_template": "k", "ttl_seconds": 600,
                              "input": {"reply": workspace}})
        assert reply.get("ok", True) is not False, reply
    cleared = call(base, "/api/cache/clear?workspace_id=p64-acme", method="POST", payload={})
    assert cleared["cleared"] == 1, cleared
    assert call(base, "/api/cache/clear", method="POST", payload={})["cleared"] == 1


def oauth(base):
    draft = {"name": "Acme", "grant_type": "client_credentials", "token_url": "https://auth.example.com/token",
             "client_id_env": "P64_CLIENT_ID", "client_secret_env": "P64_CLIENT_SECRET"}
    call(base, "/api/integrations/oauth", method="POST", status=201, payload={**draft, "id": "acme-api"})
    for twin in ("acme_api", "Acme-API"):
        refused = call(base, "/api/integrations/oauth", method="POST", status=409, payload={**draft, "id": twin})
        assert "differs only" in refused["message"], refused
    call(base, "/api/integrations/oauth", method="POST", status=201, payload={**draft, "id": "acme-api2"})


def n8n(base):
    secrets = ["hunter2pass", "abc123def456", "live-0123456789", "s3cr3t-value-000"]
    export = {"name": "Leaky", "nodes": [
        {"id": "1", "name": "Start", "type": "n8n-nodes-base.manualTrigger", "typeVersion": 1, "position": [0, 0], "parameters": {}},
        {"id": "2", "name": "Call", "type": "n8n-nodes-base.httpRequest", "typeVersion": 4, "position": [200, 0], "parameters": {
            "method": "POST",
            "url": f"https://user:{secrets[0]}@api.example.com/v1/items?page=2&access_token={secrets[1]}",
            "sendQuery": True,
            "queryParameters": {"parameters": [{"name": "api_key", "value": secrets[2]}, {"name": "limit", "value": "10"}]},
            "sendBody": True,
            "jsonBody": json.dumps({"client_secret": secrets[3], "name": "x"})}}],
        "connections": {"Start": {"main": [[{"node": "Call", "type": "main", "index": 0}]]}}}
    converted = call(base, "/api/integrations/n8n/convert", method="POST",
                     payload={"workflow": export, "save": True, "workflow_id": "p64-leaky"})
    text = json.dumps(converted)
    for secret in secrets:
        assert secret not in text, secret
    http = next(node for node in converted["workflow"]["nodes"] if node["kind"] == "http")["http"]
    assert http["url"] == "https://api.example.com/v1/items?page=2", http
    assert http["query_params"] == {"limit": "10"} and http["body_json"] == {"name": "x"}, http
    assert "credential profile" in json.dumps(converted["report"]), converted["report"]
    return secrets


def half_answers(base, provider, other):
    for model in ("whole", "breaks", "cut", "moved"):
        call(base, "/api/model-providers", method="POST", status=201, payload={
            "id": f"p64-{model}", "name": model, "kind": "openai_compatible", "classification": "standard",
            "locality": "local", "model_id": model, "base_url": f"http://127.0.0.1:{provider.server_port}/v1",
            "enabled": True})
        node = {"id": "ask", "kind": "llm", "model": {"provider_id": f"p64-{model}", "prompt": "Say it"}}
        save(base, chain(f"p64-llm-{model}", [node], schema=26))
    whole = run_to_end(base, "p64-llm-whole", {})
    assert whole["state"] == "succeeded" and "half an answer" in json.dumps(step(whole, "ask")["output"]), whole
    for model in ("breaks", "cut", "moved"):
        run = run_to_end(base, f"p64-llm-{model}", {})
        assert run["state"] != "succeeded", (model, run)
    # A provider that moved is reported; the request is not sent after it.
    assert other.seen_auth == [], other.seen_auth


def main():
    site, other_site = serve(Site), serve(Site)
    other_site.is_other = True
    site.other_port = other_site.server_port
    provider, other_provider = serve(Provider), serve(Provider)
    provider.other_port = other_provider.server_port
    os.environ.update({CANARY_ENV: CANARY, TOKEN_ENV: TOKEN, "REDDINGTON_ALLOW_LOCAL_WEB_EXTRACT": "1",
                       "P64_CLIENT_ID": "client", "P64_CLIENT_SECRET": "not-a-real-secret"})
    with TemporaryDirectory() as tmp:
        database = Path(tmp) / "phase64.sqlite"
        with launch(test_binary(), database) as base:
            sandbox(base)
            redirects(base, site, other_site)
            addresses(base)
            workspace_in_the_address(base)
            oauth(base)
            secrets = n8n(base)
            half_answers(base, provider, other_provider)
            assert call(base, "/api/system/health")["node_kind_count"] == 28
        connection = sqlite3.connect(database)
        try:
            assert connection.execute("PRAGMA user_version").fetchone()[0] == 69
        finally:
            connection.close()
        stored = b"".join(path.read_bytes() for path in Path(tmp).iterdir() if path.is_file())
        for value in [CANARY, TOKEN, *secrets]:
            assert value.encode() not in stored, value[:6]
    print(json.dumps({"studio_phase64_review_security": "passed"}))


if __name__ == "__main__":
    sys.exit(main())
