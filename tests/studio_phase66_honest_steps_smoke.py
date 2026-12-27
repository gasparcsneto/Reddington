"""A step that did not get an answer says so: no invented replies, no calls reported that never ran."""
import json
import sqlite3
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from stand_in_model import REPLY, serving
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step

RETRY = {"max_retries": 0, "backoff_ms": 10}


class Broken(BaseHTTPRequestHandler):
    """A model endpoint that is there and fails every request."""
    calls = 0

    def log_message(self, format, *args):
        return

    def do_POST(self):
        type(self).calls += 1
        self.rfile.read(int(self.headers.get("Content-Length", "0")))
        body = b'{"error": {"message": "the model is on fire"}}'
        self.send_response(500)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def provider(base, provider_id, url, enabled=True):
    call(base, "/api/model-providers", method="POST", status=201, payload={
        "id": provider_id, "name": provider_id, "kind": "openai_compatible", "classification": "standard",
        "locality": "local", "model_id": "stand-in", "base_url": url, "enabled": enabled})


def agent(node_id, provider_id, fallback=None):
    binding = {"provider_id": provider_id, "prompt": "Answer the input.", "output_field": "reply"}
    if fallback:
        binding["fallback_provider_id"] = fallback
    return {"id": node_id, "kind": "agent", "agent": binding, "retry": RETRY}


def member(member_id, provider_id):
    return {"id": member_id, "name": member_id.title(), "role": member_id.title(), "provider_id": provider_id,
            "system_prompt": "Do your part."}


def crew(node_id, *members):
    return {"id": node_id, "kind": "crew", "retry": RETRY,
            "crew": {"mode": "sequential", "rounds": 1, "task_prompt": "Review the input.", "members": list(members)}}


def agents(base):
    # A model that was asked and failed: the step fails. It used to succeed with
    # "<agent> (<harness>) routed to <provider> / <model> [...]" as its reply.
    save(base, chain("honest-agent-broken", [agent("worker", "broken")]))
    before = Broken.calls
    run = run_to_end(base, "honest-agent-broken", {"prompt": "hello"})
    assert run["state"] == "dead_letter", run
    assert Broken.calls > before, "the broken model was never asked"
    assert "routed to" not in json.dumps(run), run
    assert step(run, "worker")["state"] != "succeeded", run

    # A fallback that answers carries the step, and the output says which model did.
    save(base, chain("honest-agent-fallback", [agent("worker", "broken", "answers")]))
    run = run_to_end(base, "honest-agent-fallback", {"prompt": "hello"})
    assert run["state"] == "succeeded", run
    output = step(run, "worker")["output"]
    assert output["reply"] == REPLY and output["used_fallback"] is True and output["model_provider"] == "answers", output
    assert "simulated" not in output, output

    # Primary and fallback both asked, both failed: a failed step.
    save(base, chain("honest-agent-both", [agent("worker", "broken", "broken-too")]))
    run = run_to_end(base, "honest-agent-both", {"prompt": "hello"})
    assert run["state"] == "dead_letter" and "routed to" not in json.dumps(run), run

    # No model to ask at all (the built-in local provider with no server configured):
    # the placeholder reply is kept, and marked so nothing takes it for a model's answer.
    save(base, chain("honest-agent-offline", [agent("worker", "llama-local")]))
    run = run_to_end(base, "honest-agent-offline", {"prompt": "hello"})
    assert run["state"] == "succeeded", run
    output = step(run, "worker")["output"]
    assert output["simulated"] is True and "routed to" in output["reply"], output


def comparisons(base):
    # A candidate whose model failed has no reply; it used to win "fastest" with an invented one.
    arena = {"id": "arena", "kind": "compare", "retry": RETRY, "compare": {
        "prompt": "Answer briefly.", "strategy": "fastest", "candidates": [
            {"id": "failing", "provider_id": "broken", "agent_id": "honest-profile"},
            {"id": "working", "provider_id": "answers"}]}}
    call(base, "/api/agent-profiles", method="POST", status=201, payload={
        "id": "honest-profile", "name": "Honest profile", "harness": "local_agent", "provider_id": "broken"})
    save(base, chain("honest-compare", [arena]))
    run = run_to_end(base, "honest-compare", {"prompt": "hello"})
    assert run["state"] == "succeeded", run
    listed = next(item for item in call(base, f"/api/runs/{run['id']}/comparisons") if item["node_id"] == "arena")
    assert step(run, "arena")["output"]["winner_candidate_id"] == "working", run
    results = {item["candidate_id"]: item for item in listed["candidates"]}
    assert results["failing"]["status"] == "error" and results["failing"]["winner"] is False, results
    assert results["working"]["status"] == "ok" and results["working"]["winner"] is True, results
    assert "routed to" not in json.dumps([run, listed]), (run, listed)


def crews(base):
    # Nobody in the crew got an answer: the step fails instead of handing on
    # "could not reach provider" as the crew's result.
    save(base, chain("honest-crew-broken", [crew("team", member("researcher", "broken"), member("critic", "broken"))]))
    run = run_to_end(base, "honest-crew-broken", {"prompt": "hello"})
    assert run["state"] == "dead_letter", run
    assert "could not reach provider" not in json.dumps(step(run, "team").get("output") or {}), run

    # One member answering is a result, with the other's failure on the record.
    save(base, chain("honest-crew-mixed", [crew("team", member("researcher", "broken"), member("critic", "answers"))]))
    run = run_to_end(base, "honest-crew-mixed", {"prompt": "hello"})
    assert run["state"] == "succeeded", run
    output = step(run, "team")["output"]
    assert REPLY in json.dumps(output), output
    assert [turn["status"] for turn in output["transcript"]] == ["error", "ok"], output


def connectors_and_checks(base):
    # A built-in connector has no server behind it: the step says nothing was called.
    call(base, "/api/mcp-connectors", method="POST", status=201,
         payload={"id": "honest-builtin", "name": "Catalog entry", "transport": "builtin"})
    tool = {"id": "tool", "kind": "mcp_tool", "mcp_tool": {"connector_id": "honest-builtin"}, "retry": RETRY}
    save(base, chain("honest-builtin", [tool]))
    run = run_to_end(base, "honest-builtin", {"prompt": "hello"})
    assert run["state"] == "succeeded" and step(run, "tool")["output"]["simulated"] is True, run

    # Chatwoot names its header `api_access_token`: the template could never be applied.
    applied = call(base, "/api/integrations/credential-templates/chatwoot/apply", method="POST", status=201,
                   payload={"base_url": "https://chat.example.test"})
    assert applied["header_name"] == "api_access_token" and applied["env_var_name"] == "CHATWOOT_API_TOKEN", applied

    # The preflight says when a node's provider is switched off.
    graph = chain("honest-preflight", [{"id": "ask", "kind": "llm", "model": {"provider_id": "switched-off", "prompt": "Hi"}}])
    report = call(base, "/api/workflows/preflight", method="POST", payload={"workspace_id": "default", "graph": graph})
    disabled = [check for check in report["checks"] if check["code"] == "provider_disabled"]
    assert len(disabled) == 1 and disabled[0]["severity"] == "fail" and disabled[0]["node_id"] == "ask", report
    assert report["ok"] is False, report
    graph = chain("honest-preflight", [{"id": "ask", "kind": "llm", "model": {"provider_id": "answers", "prompt": "Hi"}}])
    report = call(base, "/api/workflows/preflight", method="POST", payload={"workspace_id": "default", "graph": graph})
    assert not [check for check in report["checks"] if check["code"] == "provider_disabled"], report


def main():
    broken = ThreadingHTTPServer(("127.0.0.1", 0), Broken)
    threading.Thread(target=broken.serve_forever, daemon=True).start()
    broken_url = f"http://127.0.0.1:{broken.server_address[1]}/v1"
    try:
        with TemporaryDirectory() as tmp, serving() as model:
            database = Path(tmp) / "honest.sqlite"
            with launch(test_binary(), database) as base:
                provider(base, "broken", broken_url)
                provider(base, "broken-too", broken_url)
                provider(base, "answers", model)
                provider(base, "switched-off", model, enabled=False)
                agents(base)
                comparisons(base)
                crews(base)
                connectors_and_checks(base)
            version = sqlite3.connect(database).execute("pragma user_version").fetchone()[0]
            assert version == 69, version
    finally:
        broken.shutdown()
    print(json.dumps({"studio_phase66_honest_steps": "passed"}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
