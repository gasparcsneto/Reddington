"""n8n AI nodes converted: an AI Agent with the model, a tool and a memory
connected under it becomes one `llm` node that points at a provider here,
and the converted workflow runs against a model."""

import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, run_to_end, save, step

SEEN = []


class Model(BaseHTTPRequestHandler):
    """An OpenAI-compatible chat endpoint that records what it was asked."""

    def log_message(self, format, *args):
        return

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))) or b"{}")
        SEEN.append(request)
        body = json.dumps({"choices": [{"message": {"role": "assistant", "content": "Order 7 ships on Friday."}}],
                           "usage": {"prompt_tokens": 9, "completion_tokens": 5, "total_tokens": 14}}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def ai(kind, name, parameters):
    return {"name": name, "type": f"@n8n/n8n-nodes-langchain.{kind}", "typeVersion": 1, "position": [0, 0],
            "parameters": parameters}


def under(kind, parent):
    return {kind: [[{"node": parent, "type": kind, "index": 0}]]}


def main_to(*targets):
    return {"main": [[{"node": target, "type": "main", "index": 0} for target in targets]]}


def export():
    return {"name": "Support chat", "nodes": [
        ai("chatTrigger", "Chat", {}),
        ai("agent", "Helper", {"promptType": "auto", "options": {"systemMessage": "You answer about orders."}}),
        ai("lmChatOpenAi", "OpenAI Chat Model", {"model": {"__rl": True, "value": "gpt-4o-mini", "mode": "list"}}),
        ai("toolHttpRequest", "Look up order", {"url": "https://example.invalid/orders"}),
        ai("memoryBufferWindow", "Window", {}),
        {"name": "Answer", "type": "n8n-nodes-base.set", "typeVersion": 3, "position": [0, 0],
         "parameters": {"assignments": {"assignments": [{"name": "answer", "value": "={{ $json.output }}"}]}}},
        ai("chainRetrievalQa", "Docs", {}),
    ], "connections": {
        "Chat": main_to("Helper"), "Helper": main_to("Answer"), "Answer": main_to("Docs"),
        "OpenAI Chat Model": under("ai_languageModel", "Helper"),
        "Look up order": under("ai_tool", "Helper"), "Window": under("ai_memory", "Helper"),
    }}


def convert(base, status=200, **more):
    return call(base, "/api/integrations/n8n/convert", method="POST", status=status,
                payload={"workflow": export(), **more})


def node(done, node_id):
    return next(item for item in done["workflow"]["nodes"] if item["id"] == node_id)


def check_conversion(base, provider):
    # No provider here serves the model yet: the built-in one stands in, and the report says so.
    done = convert(base)
    report = done["report"]
    assert report["valid"] is True, report
    assert node(done, "helper") == {"id": "helper", "kind": "llm", "model": {
        "provider_id": "llama-local", "prompt": "You answer about orders.\n\n{{input.prompt}}",
        "output_field": "output"}}, node(done, "helper")
    assert report["attached"] == ["Look up order", "OpenAI Chat Model", "Window"] and report["dropped"] == [], report
    # Only the node this converter does not read is a placeholder.
    assert report["placeholders"] == 1 and node(done, "docs")["kind"] == "set", report
    reasons = " | ".join(item["reason"] for item in report["pending"])
    for expected in ("n8n used the model `gpt-4o-mini` (lmChatOpenAi); no provider here serves it",
                     "1 tool(s) connected in n8n (Look up order) are not called by an llm node",
                     "the chat memory connected in n8n is not carried over",
                     "The message arrives as `prompt` here",
                     "only the AI Agent, the Basic LLM Chain and OpenAI's message-a-model node are converted"):
        assert expected in reasons, (expected, reasons)

    # With a provider that serves that model, it is the one written.
    call(base, "/api/model-providers", method="POST", status=201, payload={
        "id": "p84-openai", "name": "p84", "kind": "openai_compatible", "classification": "standard",
        "locality": "local", "model_id": "gpt-4o-mini", "base_url": provider, "enabled": True})
    done = convert(base, save=True, workflow_id="p84-chat")
    assert node(done, "helper")["model"]["provider_id"] == "p84-openai", node(done, "helper")
    reasons = " | ".join(item["reason"] for item in done["report"]["pending"])
    assert "the provider `p84-openai`, which serves that model here, was written" in reasons, reasons
    assert done["saved"]["workflow_id"] == "p84-chat", done["saved"]

    # A provider asked for wins; one that does not exist is refused, and nothing is saved.
    asked = convert(base, model_provider_id="llama-local")
    assert node(asked, "helper")["model"]["provider_id"] == "llama-local", node(asked, "helper")
    refused = convert(base, status=400, model_provider_id="p84-absent", save=True, workflow_id="p84-refused")
    assert "model provider that does not exist" in refused["message"], refused
    call(base, "/api/workflows/p84-refused", status=404)
    # A provider that is switched off is not picked for its model.
    call(base, "/api/model-providers/p84-openai", method="PUT", payload={
        "name": "p84", "kind": "openai_compatible", "classification": "standard", "locality": "local",
        "model_id": "gpt-4o-mini", "base_url": provider, "enabled": False, "expected_revision": 1})
    assert node(convert(base), "helper")["model"]["provider_id"] == "llama-local"
    call(base, "/api/model-providers/p84-openai", method="PUT", payload={
        "name": "p84", "kind": "openai_compatible", "classification": "standard", "locality": "local",
        "model_id": "gpt-4o-mini", "base_url": provider, "enabled": True, "expected_revision": 2})


def check_run(base):
    stored = call(base, "/api/workflows/p84-chat")["workflow"]
    assert stored["permission_mode"] == "plan", stored["permission_mode"]
    stored["permission_mode"] = "full_access"
    stored["id"] = "p84-chat-run"
    save(base, stored)
    run = run_to_end(base, "p84-chat-run", {"prompt": "Where is order 7?"})
    assert run["state"] == "succeeded", run
    assert step(run, "helper")["output"]["output"] == "Order 7 ships on Friday.", step(run, "helper")
    # The step after the agent finds the reply where n8n's expression looked for it.
    assert step(run, "answer")["output"]["answer"] == "Order 7 ships on Friday.", step(run, "answer")
    assert len(SEEN) == 1, SEEN
    sent = json.dumps(SEEN[0]["messages"])
    assert "You answer about orders." in sent and "Where is order 7?" in sent, sent
    assert SEEN[0]["model"] == "gpt-4o-mini", SEEN[0]


def main():
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    provider = f"http://127.0.0.1:{mock.server_address[1]}/v1"
    try:
        with TemporaryDirectory() as tmp:
            with launch(test_binary(), Path(tmp) / "phase84.sqlite") as base:
                check_conversion(base, provider)
                check_run(base)
    finally:
        mock.shutdown()
    print("phase 84 n8n ai nodes smoke passed")


if __name__ == "__main__":
    main()
