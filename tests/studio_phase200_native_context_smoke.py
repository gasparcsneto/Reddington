"""Bound native Chat history and workflow agent tool context through the real server."""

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

        def log_message(self, *args):
            pass

        def do_POST(self):
            body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            prompt = body["messages"][-1]["content"]
            if prompt.startswith("Workflow context fixture"):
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
            self.send_response(200)
            self.send_header("Content-Type", media)
            self.send_header("Content-Length", str(len(wire)))
            self.end_headers()
            self.wfile.write(wire)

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
    print(json.dumps({"studio_phase200_native_context": "passed"}))


if __name__ == "__main__":
    main()
