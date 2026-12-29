"""Persist preset allow-lists and exercise them through workflow runs and linked chat."""

from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import threading

from server_harness import launch, test_binary
from studio_phase52_run_ceilings_smoke import call, chain, run_to_end, save
from studio_phase183_thread_title_smoke import provider, thread

FLOW = "preset-flow"
PROFILE = "preset-profile"
PROVIDER = "preset-fixture"


@contextmanager
def model_fixture():
    class Model(BaseHTTPRequestHandler):
        prompts = []

        def log_message(self, *args):
            pass

        def do_POST(self):
            request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            messages = "\n".join(message["content"] or "" for message in request["messages"])
            self.prompts.append(messages)
            if "- calculator:" not in messages:
                answer = "Fixture ran without tools."
            elif '"value":42.0' in messages:
                answer = "Fixture calculated forty-two."
            else:
                answer = json.dumps({"tool": "calculator", "arguments": {"expression": "6 * 7"}})
            body = json.dumps({"choices": [{"message": {"content": answer}}]}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    server = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    worker = threading.Thread(target=server.serve_forever, daemon=True)
    worker.start()
    try:
        yield Model, f"http://127.0.0.1:{server.server_port}/v1"
    finally:
        server.shutdown()
        worker.join()
        server.server_close()


def workflow(workflow_id, **binding):
    workflow = chain(workflow_id, [{
        "id": "worker", "kind": "agent", "position": {"x": 330, "y": 135}, "agent": {
            "profile_id": PROFILE, "provider_id": PROVIDER, "harness": "openai_compatible",
            "prompt": "Use the tool fixture.", "output_field": "reply", **binding,
        },
    }])
    workflow["nodes"][0]["position"] = {"x": 60, "y": 135}
    return workflow


def chat(base, workflow_id):
    session = thread(base, mode="workflow", workflow_id=workflow_id, provider_id=None)
    result = call(base, f"/api/chat/sessions/{session}/messages", method="POST", payload={"content": "Run the fixture."})
    return result["assistant"]["content"]


def main():
    with TemporaryDirectory() as folder, model_fixture() as (fixture, url):
        with launch(test_binary(), Path(folder) / "presets.sqlite") as base:
            provider(base, PROVIDER, url)
            call(base, "/api/agent-profiles", method="POST", status=201, payload={
                "id": PROFILE, "name": "Preset profile", "harness": "openai_compatible",
                "provider_id": PROVIDER, "allowed_tools": ["calculator"],
            })
            save(base, workflow(FLOW))
            if "--browser" in sys.argv:
                script = Path(__file__).parent / "e2e" / "phase198_agent_tool_presets.cjs"
                subprocess.run(["node", str(script)], check=True, timeout=110,
                               env={**os.environ, "REDDINGTON_PHASE198_BASE": base})
                print(json.dumps({"studio_phase198_agent_tool_presets_browser": "passed"}))
                return

            run = run_to_end(base, FLOW)
            step = next(step for step in run["steps"] if step["node_id"] == "worker")
            assert run["state"] == "succeeded" and step["output"]["reply"] == "Fixture calculated forty-two.", step
            assert len(fixture.prompts) == 2, len(fixture.prompts)
            explicit = "preset-explicit-empty"
            save(base, workflow(explicit, allowed_tools=[]))
            assert chat(base, explicit) == "Fixture ran without tools."
            assert len(fixture.prompts) == 3 and "- calculator:" not in fixture.prompts[-1]
            assert chat(base, FLOW) == "Fixture calculated forty-two."
            assert len(fixture.prompts) == 5 and '"value":42.0' in fixture.prompts[-1]
    print(json.dumps({"studio_phase198_agent_tool_presets": "passed"}))


if __name__ == "__main__":
    main()
