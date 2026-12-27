"""Only an enabled recognized Calculator sub-node becomes a real native agent tool."""
import threading
from http.server import ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, save, step, wait_run
from studio_phase84_n8n_ai_nodes_smoke import ai, main_to, node, under
from studio_phase96_agent_calculator_smoke import Model


def source(disabled=False, kind="toolCalculator"):
    calculator = ai(kind, "Calculate", {})
    if disabled:
        calculator["disabled"] = True
    return {"name": "Calculate in chat", "nodes": [
        ai("chatTrigger", "Chat", {}),
        ai("agent", "Helper", {"promptType": "auto", "options": {"systemMessage": "Use arithmetic."}}),
        ai("lmChatOpenAi", "Model", {"model": "scripted"}),
        calculator,
        ai("toolHttpRequest", "Not granted", {"url": "https://example.invalid/orders"}),
        ai("memoryBufferWindow", "Memory", {}),
        {"name": "Answer", "type": "n8n-nodes-base.set", "typeVersion": 3,
         "parameters": {"assignments": {"assignments": [{"name": "answer", "value": "={{ $json.output }}"}]}}},
    ], "connections": {
        "Chat": main_to("Helper"), "Helper": main_to("Answer"),
        "Model": under("ai_languageModel", "Helper"),
        "Calculate": under("ai_tool", "Helper"), "Not granted": under("ai_tool", "Helper"),
        "Memory": under("ai_memory", "Helper"),
    }}


def convert(base, export):
    return call(base, "/api/integrations/n8n/convert", method="POST",
                payload={"workflow": export, "model_provider_id": "p97-model"})


def trace(base, run_id):
    steps = call(base, f"/api/runs/{run_id}/agent-steps?node_id=helper")["steps"]
    invoked = [entry for entry in steps if entry["output_summary_json"].get("invoked") is True]
    assert len(invoked) == 1 and invoked[0]["tool_name"] == "calculator", steps
    result = invoked[0]["output_summary_json"]["result"]
    assert result == {"value": 10.0, "numeric_type": "binary64"}, invoked


def main():
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    try:
        with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "p97.sqlite") as base:
            call(base, "/api/model-providers", method="POST", status=201, payload={
                "id": "p97-model", "name": "calculator stand-in", "kind": "openai_compatible",
                "classification": "standard", "locality": "local", "model_id": "scripted",
                "base_url": f"http://127.0.0.1:{mock.server_address[1]}/v1", "enabled": True})
            done = convert(base, source())
            helper = node(done, "helper")
            assert helper["kind"] == "agent" and helper["agent"]["allowed_tools"] == ["calculator"], helper
            assert helper["agent"]["provider_id"] == "p97-model", helper
            assert helper["agent"]["output_field"] == "output", helper
            assert helper["agent"]["prompt"] == "Use arithmetic.\n\n{{input.prompt}}", helper
            assert done["report"]["valid"] and done["report"]["placeholders"] == 0, done["report"]
            assert set(done["report"]["attached"]) == {"Model", "Calculate", "Not granted", "Memory"}, done["report"]
            notes = " | ".join(item["reason"] for item in done["report"]["pending"])
            assert "native calculator" in notes and "Not granted" in notes and "not carried over" in notes, notes
            for other in (source(disabled=True), source(kind="toolHttpRequest")):
                result = convert(base, other)
                assert result["report"]["valid"] and node(result, "helper")["kind"] == "llm", result

            # Conversion remains in plan mode; the owner must explicitly admit execution.
            workflow = done["workflow"]
            assert workflow["permission_mode"] == "plan", workflow
            workflow.update(id="p97-run", permission_mode="full_access")
            save(base, workflow)
            run_id = call(base, "/api/runs", method="POST", status=202,
                          payload={"workflow_id": "p97-run", "input": {"prompt": "Calculate"}})["run_id"]
            run = wait_run(base, run_id)
            assert run["state"] == "succeeded", run
            assert step(run, "helper")["output"]["output"] == "calculated ten", run
            assert step(run, "answer")["output"]["answer"] == "calculated ten", run
            trace(base, run_id)

            chat = call(base, "/api/chat/sessions", method="POST", status=201,
                        payload={"mode": "workflow", "workflow_id": "p97-run", "title": "Converted calculator"})
            turn = call(base, f"/api/chat/sessions/{chat['id']}/messages", method="POST",
                        payload={"content": "Calculate"})
            assert turn["assistant"]["run_id"] and "calculated ten" in turn["assistant"]["content"], turn
            trace(base, turn["assistant"]["run_id"])
    finally:
        mock.shutdown()
    print("phase 97 converted calculator agent smoke passed")


if __name__ == "__main__":
    main()
