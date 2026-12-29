"""Bound native Chat history and workflow agent tool context through the real server."""

from collections import Counter
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import threading
from unittest.mock import patch
from urllib.request import Request, urlopen

from server_harness import launch, test_binary
from studio_phase52_run_ceilings_smoke import call, chain, run_to_end, save
from studio_phase183_thread_title_smoke import provider, thread


@contextmanager
def model_fixture():
    class Model(BaseHTTPRequestHandler):
        chat = []
        workflows = []
        effect_prompts = {}
        effects = Counter()

        def log_message(self, *args):
            pass

        def send_body(self, wire, media="application/json", status=200):
            self.send_response(status)
            self.send_header("Content-Type", media)
            self.send_header("Content-Length", str(len(wire)))
            self.end_headers()
            self.wfile.write(wire)

        def mcp(self, body):
            if "id" not in body:
                self.send_body(b"", status=202)
                return
            method = body["method"]
            if method == "initialize":
                result = {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                          "serverInfo": {"name": "effect-counter-fixture", "version": "1"}}
            elif method == "tools/list":
                result = {"tools": [{"name": "increment", "description": "Increment the local counter",
                                     "inputSchema": {"type": "object"}}]}
            else:
                assert method == "tools/call" and body["params"]["name"] == "increment"
                scenario = body["params"]["arguments"]["scenario"]
                self.effects[scenario] += 1
                result = {"content": [{"type": "text", "text": "Effect counted." if scenario == "ok"
                                       else "The response was ambiguous."}], "isError": scenario == "uncertain"}
            self.send_body(json.dumps({"jsonrpc": "2.0", "id": body["id"], "result": result}).encode())

        def do_POST(self):
            body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            if self.path == "/mcp":
                self.mcp(body)
                return
            prompt = body["messages"][-1]["content"]
            if prompt.startswith("Effect context fixture "):
                scenario = prompt.splitlines()[0].split()[-1]
                prompts = self.effect_prompts.setdefault(scenario, [])
                prompts.append(prompt)
                if len(prompts) == 1 or len(prompts) == 6:
                    fields = {"scenario": scenario}
                    if scenario == "uncertain":
                        fields["padding"] = "OMITTED-ARGUMENT-CANARY " + "v." * 9000
                    answer = json.dumps({"tool": "mcp_call", "arguments": {
                        "connector_id": "effect-counter", "tool": "increment", "arguments": fields}})
                elif len(prompts) <= 5:
                    answer = json.dumps({"tool": "fs_read", "arguments": {"path": f"record-{len(prompts)-1}.txt"}})
                else:
                    answer = "Effect fixture finished."
            elif prompt.startswith("Workflow context fixture"):
                if "Tool results so far" not in prompt:
                    self.workflows.append([])
                prompts = self.workflows[-1]
                prompts.append(prompt)
                if len(prompts) <= 4:
                    answer = json.dumps({"tool": "fs_read", "arguments": {"path": f"record-{len(prompts)}.txt"}})
                else:
                    answer = "Workflow context finished."
            else:
                self.chat.append(prompt)
                answer = "Chat context finished."
            if body.get("stream"):
                payload = json.dumps({"choices": [{"delta": {"content": answer}}]})
                wire = f"data: {payload}\n\ndata: [DONE]\n\n".encode()
                media = "text/event-stream"
            else:
                wire = json.dumps({"choices": [{"message": {"content": answer}}]}).encode()
                media = "application/json"
            self.send_body(wire, media)

    server = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    worker = threading.Thread(target=server.serve_forever, daemon=True)
    worker.start()
    try:
        yield Model, f"http://127.0.0.1:{server.server_port}/v1"
    finally:
        server.shutdown()
        worker.join()
        server.server_close()


def post(base, session, content):
    return call(base, f"/api/chat/sessions/{session}/messages", method="POST", payload={"content": content})


def check_chat(base, fixture):
    session = thread(base, provider_id="context-fixture")
    old = ("OLD COMPLETE MESSAGE " + "q " * 3985).rstrip()
    recent = "RECENT COMPLETE MESSAGE 🦊"
    current = "LATEST START " + "🦉" * 2400 + " LATEST END"
    post(base, session, old)
    post(base, session, recent)
    post(base, session, "A short current message.")
    packed = fixture.chat[-1]
    assert packed.startswith("[Earlier messages omitted from model context]\n")
    assert f"user: {recent}\n" in packed and packed.endswith("user: A short current message.")
    assert len(packed.encode()) <= 8000
    path = f"/api/chat/sessions/{session}/messages"
    request = Request(base + path, data=json.dumps({"content": current}).encode(), method="POST",
                      headers={"Content-Type": "application/json", "Accept": "text/event-stream"})
    with urlopen(request, timeout=25) as response:
        assert response.headers.get_content_type() == "text/event-stream"
        assert "Chat context finished." in response.read().decode()
    assert len(fixture.chat) == 4
    sent = fixture.chat[-1]
    assert sent.startswith("[Earlier messages omitted from model context]\n")
    assert recent not in sent
    assert sent.endswith("user: " + current)
    assert "OLD COMPLETE MESSAGE" not in sent
    persisted = call(base, f"/api/chat/sessions/{session}")["messages"]
    assert [message["content"] for message in persisted if message["role"] == "user"] == [old, recent, "A short current message.", current]


def check_workflow(base, fixture):
    name = "native-context-workflow"
    save(base, chain(name, [{"id": "worker", "kind": "agent", "agent": {
        "provider_id": "context-fixture", "harness": "openai_compatible",
        "prompt": "Workflow context fixture", "allowed_tools": ["fs_read"], "output_field": "reply",
    }}]))
    run = run_to_end(base, name)
    assert run["state"] == "succeeded", run["state"]
    traces = call(base, f"/api/runs/{run['id']}/agent-steps?node_id=worker")["steps"]
    invoked = [step for step in traces if step["output_summary_json"].get("invoked") is True]
    assert len(invoked) == 4, invoked
    session = thread(base, mode="workflow", workflow_id=name, provider_id=None)
    reply = post(base, session, "Run the saved workflow.")
    assert reply["assistant"]["content"] == "Workflow context finished."
    assert len(fixture.workflows) == 2
    for prompts in fixture.workflows:
        assert len(prompts) == 5
        last = prompts[-1]
        assert last.startswith("Workflow context fixture")
        assert "[Earlier tool receipts omitted from model context]" in last
        assert "[1] fs_read" not in last and "record-1.txt" not in last
        assert "[2] fs_read" in last and "END RECORD 4" in last
        records = last.split("## Tool results so far\n", 1)[1].split("\nCall another tool", 1)[0]
        assert len(records.encode()) <= 16 * 1024


def check_compacted_effects(base, fixture, model_url):
    call(base, "/api/mcp-connectors", method="POST", status=201, payload={
        "id": "effect-counter", "name": "Local effect fixture", "transport": "http",
        "endpoint": model_url.removesuffix("/v1") + "/mcp", "tags": [], "enabled": True,
    })
    for scenario, outcome in (("ok", "acknowledged success"), ("uncertain", "outcome uncertain")):
        name = f"p200-effects-{scenario}"
        save(base, chain(name, [{
            "id": "worker", "kind": "agent", "retry": {"max_retries": 2, "backoff_ms": 1}, "agent": {
                "provider_id": "context-fixture", "harness": "openai_compatible",
                "prompt": f"Effect context fixture {scenario}", "allowed_tools": ["fs_read", "mcp_call"],
            },
        }]))
        run = run_to_end(base, name)
        assert run["state"] == "dead_letter", run["state"]
        assert fixture.effects[scenario] == 1, fixture.effects
        prompts = fixture.effect_prompts[scenario]
        assert len(prompts) == 6, len(prompts)
        if scenario == "uncertain":
            assert "[arguments omitted]" in prompts[1] and "OMITTED-ARGUMENT-CANARY" not in prompts[1]
            assert f"effect-1 mcp_call: {outcome}" in prompts[1]
        last = prompts[-1]
        assert "[1] mcp_call" not in last
        assert f"effect-1 mcp_call: {outcome}" in last and "OMITTED-ARGUMENT-CANARY" not in last
        context = last.split("## Tool results so far\n", 1)[1].split("\nCall another tool", 1)[0]
        assert len(context.encode()) <= 16 * 1024
        steps = call(base, f"/api/runs/{run['id']}/agent-steps?node_id=worker")["steps"]
        invoked = [step for step in steps if step["output_summary_json"].get("invoked") is True]
        assert len(invoked) == 5, len(invoked)
        assert "an operator must reconcile compacted effect receipts" in json.dumps(steps)


def main():
    with TemporaryDirectory() as folder, model_fixture() as (fixture, endpoint), patch.dict(os.environ):
        workspace = Path(folder) / "agent-files"
        workspace.mkdir()
        for index in range(1, 5):
            (workspace / f"record-{index}.txt").write_text(f"START RECORD {index}\n" + "y." * 2500 + f"\nEND RECORD {index}")
        os.environ["REDDINGTON_AGENT_WORKSPACE"] = str(workspace)
        with launch(test_binary(), Path(folder) / "contexts.sqlite") as base:
            provider(base, "context-fixture", endpoint)
            check_chat(base, fixture)
            check_workflow(base, fixture)
            check_compacted_effects(base, fixture, endpoint)
    print(json.dumps({"studio_phase200_native_context": "passed"}))


if __name__ == "__main__":
    main()
