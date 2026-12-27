"""Review fixes: answers that were made up are now the real ones, or an honest "no"."""
import http.client
import json
import sqlite3
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import urlparse

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step

RETRY = {"max_retries": 0, "backoff_ms": 10}
REPLY = "A real answer from the stand-in model."
SLOW = 0.6


class Peer(BaseHTTPRequestHandler):
    """An OpenAI-compatible model (slow for prompts that say SLOW, failing for BROKEN) and an MCP server at /mcp."""

    def log_message(self, format, *args):
        return

    def send_json(self, body, status=200):
        raw = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))) or b"{}")
        if self.path.startswith("/mcp"):
            if "id" not in request:
                self.send_response(202)
                self.send_header("Content-Length", "0")
                self.end_headers()
                return
            if request["method"] == "initialize":
                result = {"protocolVersion": "2025-06-18", "capabilities": {}, "serverInfo": {"name": "p68", "version": "1"}}
            else:
                result = {"tools": [{"name": name, "description": name, "inputSchema": {"type": "object"}}
                                    for name in ("lookup", "store", "search")]}
            self.send_json({"jsonrpc": "2.0", "id": request["id"], "result": result})
            return
        prompt = json.dumps(request.get("messages", []))
        if "BROKEN" in prompt:
            self.send_json({"error": {"message": "the model is on fire"}}, status=500)
            return
        reply = REPLY
        if "SLOW" in prompt:
            time.sleep(SLOW)
            reply = "slow " + prompt.split("SLOW ")[1].split('"')[0].split("\\")[0]
        if request.get("stream"):
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            frame = json.dumps({"choices": [{"delta": {"content": reply}}]})
            self.wfile.write(f"data: {frame}\n\ndata: [DONE]\n\n".encode())
            self.wfile.flush()
            return
        self.send_json({"choices": [{"message": {"content": reply}, "finish_reason": "stop"}]})


def post(base, path, payload):
    target = urlparse(base)
    connection = http.client.HTTPConnection(target.hostname, target.port, timeout=40)
    try:
        connection.request("POST", path, json.dumps(payload).encode(), {"Content-Type": "application/json"})
        response = connection.getresponse()
        return response.status, response.getheader("Content-Type", ""), response.read().decode()
    finally:
        connection.close()


def frames(body):
    """The data lines of a server-sent stream, comments and blanks left out."""
    return [line[len("data: "):] for line in body.splitlines() if line.startswith("data: ")]


def published_endpoint(base):
    ask = {"id": "ask", "kind": "llm", "retry": RETRY, "model": {"provider_id": "p68-model", "prompt": "{{input.prompt}}"}}
    for slug in ("p68-answers", "p68-breaks"):
        save(base, chain(slug, [ask]))
        call(base, f"/api/workflows/{slug}/publish", method="POST", status=201,
             payload={"slug": slug, "title": slug, "mode": "chat"})

    # The whole object: the answer, and what the run's model calls came to.
    status, _, body = post(base, "/v1/chat/completions",
                           {"model": "reddington/p68-answers", "messages": [{"role": "user", "content": "Say something."}]})
    assert status == 200, (status, body)
    whole = json.loads(body)
    assert whole["choices"][0]["message"]["content"] == REPLY, whole
    usage = whole["usage"]
    assert usage["prompt_tokens"] > 0 and usage["completion_tokens"] > 0, usage
    assert usage["total_tokens"] == usage["prompt_tokens"] + usage["completion_tokens"], usage

    # `stream: true` gets a stream. It used to get the whole object, which a streaming client cannot read.
    status, content_type, body = post(base, "/v1/chat/completions", {
        "model": "reddington/p68-answers", "stream": True, "messages": [{"role": "user", "content": "Say something."}]})
    assert status == 200 and content_type.startswith("text/event-stream"), (status, content_type, body)
    sent = frames(body)
    assert sent[-1] == "[DONE]", sent
    chunks = [json.loads(item) for item in sent[:-1]]
    assert all(chunk["object"] == "chat.completion.chunk" for chunk in chunks), chunks
    assert len({chunk["id"] for chunk in chunks}) == 1 and chunks[0]["id"].startswith("chatcmpl-reddington-"), chunks
    assert chunks[0]["choices"][0]["delta"] == {"role": "assistant", "content": ""}, chunks[0]
    text = "".join(chunk["choices"][0]["delta"].get("content", "") for chunk in chunks)
    assert text == REPLY, text
    last = chunks[-1]
    assert last["choices"][0]["finish_reason"] == "stop" and last["choices"][0]["delta"] == {}, last
    assert last["usage"]["total_tokens"] > 0, last
    assert all(chunk["choices"][0]["finish_reason"] is None for chunk in chunks[:-1]), chunks

    # A run that fails gives an error, in either form, never an answer.
    failing = {"model": "reddington/p68-breaks", "messages": [{"role": "user", "content": "BROKEN"}]}
    status, _, body = post(base, "/v1/chat/completions", failing)
    assert status == 502 and "choices" not in json.loads(body), (status, body)
    status, content_type, body = post(base, "/v1/chat/completions", {**failing, "stream": True})
    assert status == 200 and content_type.startswith("text/event-stream"), (status, body)
    sent = frames(body)
    assert sent[-1] == "[DONE]" and json.loads(sent[-2])["error"]["code"] == "run_failed", sent
    assert not any("content" in json.loads(item).get("choices", [{}])[0].get("delta", {}) and
                   json.loads(item)["choices"][0]["delta"]["content"] for item in sent[:-1] if "choices" in item), sent
    # A model that does not exist is refused before any stream starts.
    status, content_type, _ = post(base, "/v1/chat/completions", {"model": "reddington/p68-nothing", "stream": True,
                                                                  "messages": [{"role": "user", "content": "x"}]})
    assert status == 404 and "json" in content_type, (status, content_type)


def connector_check(base, peer):
    def connector(connector_id, endpoint):
        call(base, "/api/mcp-connectors", method="POST", status=201,
             payload={"id": connector_id, "name": connector_id, "transport": "http", "endpoint": endpoint, "enabled": True})
        return call(base, f"/api/mcp-connectors/{connector_id}/check", method="POST", payload={})

    # A server that answers: healthy, with the number of tools it listed.
    up = connector("p68-up", f"{peer}/mcp")
    assert up["ok"] is True and up["health_status"] == "healthy" and up["contacted"] is True and up["tools"] == 3, up
    # Nothing listening: the form is filled in, and that used to be reported as healthy.
    down = connector("p68-down", "http://127.0.0.1:9/mcp")
    assert down["ok"] is False and down["health_status"] == "unhealthy" and down["contacted"] is True, down
    assert any("did not answer" in issue for issue in down["issues"]), down
    listed = {item["id"]: item["health_status"] for item in call(base, "/api/mcp-connectors")}
    assert listed["p68-up"] == "healthy" and listed["p68-down"] == "unhealthy", listed
    # A built-in entry has nothing to contact, and says so.
    call(base, "/api/mcp-connectors", method="POST", status=201,
         payload={"id": "p68-builtin", "name": "Catalog entry", "transport": "builtin"})
    builtin = call(base, "/api/mcp-connectors/p68-builtin/check", method="POST", payload={})
    assert builtin["contacted"] is False and any("no server to contact" in issue for issue in builtin["issues"]), builtin


def parallel_loop(base):
    def loop(mode):
        return {"id": "each", "kind": "loop", "retry": RETRY, "loop": {
            "items_path": "items", "item_var": "item", "mode": mode, "max_iterations": 8,
            "action_kind": "llm", "continue_on_error": False, "provider_id": "p68-model", "prompt": "SLOW {{item}}"}}

    took = {}
    for mode in ("sequential", "parallel"):
        save(base, chain(f"p68-loop-{mode}", [loop(mode)]))
        started = time.time()
        run = run_to_end(base, f"p68-loop-{mode}", {"items": ["a", "b", "c", "d"]})
        took[mode] = time.time() - started
        assert run["state"] == "succeeded", run
        output = step(run, "each")["output"]
        # Whatever the order they came back in, the results keep the order of the items.
        assert [item["index"] for item in output["results"]] == [0, 1, 2, 3], output
        assert [item["output"] for item in output["results"]] == ["slow a", "slow b", "slow c", "slow d"], output
    assert took["sequential"] >= 4 * SLOW, took
    # Four calls at once take about as long as one; it used to take as long as four.
    assert took["parallel"] < 2.5 * SLOW, took
    return {mode: round(seconds, 2) for mode, seconds in took.items()}


def self_check(base, database):
    report = call(base, "/api/system/self-check", method="POST", payload={})
    checks = {item["name"]: item for item in report["checks"]}
    assert report["ok"] is True, report
    assert {"database_read", "database_write", "starter_templates", "node_registry", "helper_scripts"} <= set(checks), checks
    assert "read by the engine" in checks["node_registry"]["detail"], checks["node_registry"]
    assert "helper scripts present" in checks["helper_scripts"]["detail"], checks["helper_scripts"]
    # The write check works in the database file and leaves nothing behind.
    tables = {row[0] for row in sqlite3.connect(database).execute("SELECT name FROM sqlite_master")}
    assert "reddington_self_check" not in tables, tables
    assert call(base, "/api/system/health")["status"] == "ok"


def main():
    peer = ThreadingHTTPServer(("127.0.0.1", 0), Peer)
    threading.Thread(target=peer.serve_forever, daemon=True).start()
    peer_url = f"http://127.0.0.1:{peer.server_address[1]}"
    try:
        with TemporaryDirectory() as tmp:
            database = Path(tmp) / "answers.sqlite"
            with launch(test_binary(), database) as base:
                call(base, "/api/model-providers", method="POST", status=201, payload={
                    "id": "p68-model", "name": "Phase 68 model", "kind": "openai_compatible", "classification": "standard",
                    "locality": "local", "model_id": "stand-in", "base_url": f"{peer_url}/v1", "enabled": True})
                published_endpoint(base)
                connector_check(base, peer_url)
                took = parallel_loop(base)
                self_check(base, database)
            assert sqlite3.connect(database).execute("pragma user_version").fetchone()[0] == 70
    finally:
        peer.shutdown()
    print(json.dumps({"studio_phase68_real_answers": "passed", "loop_seconds": took}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
