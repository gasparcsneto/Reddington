"""Item settings through workflow admission, Chat and the Canvas editor."""

import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step
from studio_phase183_thread_title_smoke import thread


def item_graph(workflow_id, nodes):
    return {**chain(workflow_id, nodes, schema=32), "item_mode": True}


def test_item_settings(base):
    nodes = [
        {"id": "first", "kind": "set", "fields": {"seen": True}, "execute_once": True},
        {"id": "result", "kind": "batch", "item_path": ["items"], "batch_size": 2,
         "always_output_data": True},
    ]
    save(base, item_graph("item-settings", nodes))
    run = run_to_end(base, "item-settings", {"items": [{"n": 1}, {"n": 2}, {"n": 3}]})
    assert run["state"] == "succeeded", run
    item, = run["output"]["result"]["items"]
    assert (item["json"]["n"], item["json"]["seen"]) == (1, True), item
    assert item["json"]["trigger"]["node_id"] == "start", item
    assert item["paired"] == [{"node": "first", "port": "main", "index": 0}], item
    empty = run_to_end(base, "item-settings", {"items": []})
    assert step(empty, "first")["output"]["items"] == [], empty
    assert empty["output"]["result"]["items"] == [{"json": {}, "paired": []}], empty

    session = thread(base, mode="workflow", workflow_id="item-settings", provider_id=None)
    reply = call(base, f"/api/chat/sessions/{session}/messages", method="POST",
                 payload={"content": "Run the workflow with this message."})["assistant"]
    chat_run = call(base, f"/api/runs/{reply['run_id']}")
    assert len(chat_run["output"]["result"]["items"]) == 1, chat_run
    assert chat_run["output"]["result"]["items"][0]["json"]["seen"] is True, chat_run

    save(base, item_graph("empty-code", [
        {"id": "code", "kind": "code", "code": {"script": "result = []"}, "always_output_data": True},
        {"id": "after", "kind": "set", "fields": {"ordinary": True}},
    ]))
    code_run = run_to_end(base, "empty-code", {"items": [{"n": 1}]})
    assert step(code_run, "code")["output"]["items"] == [{"json": {}, "paired": []}], code_run
    assert code_run["output"]["after"]["items"][0]["paired"] == [
        {"node": "code", "port": "main", "index": 0}], code_run

    legacy = chain("legacy-settings-rejected", nodes, schema=32)
    save(base, legacy, status=400)


def test_item_failures(base):
    for policy in ("route_error", "continue"):
        flow = item_graph("item-" + policy.replace("_", "-"), [
            {"id": "code", "kind": "code", "on_error": policy,
             "retry": {"max_retries": 1, "backoff_ms": 0},
             "code": {"script": "result = [{'json': {}, 'sources': [99]}]"}},
            {"id": "after", "kind": "set", "fields": {"ordinary": True}},
        ])
        if policy == "route_error":
            flow["nodes"].append({"id": "recover", "kind": "set", "fields": {"recovered": True}})
            flow["edges"].append({"from": "code", "from_port": "error", "to": "recover", "to_port": "main"})
        save(base, flow)
        run = run_to_end(base, flow["id"], {"items": [{"n": 1}, {"n": 2}]})
        assert run["state"] == "succeeded", run
        code = step(run, "code")
        assert code["attempt"] == 2, code
        assert [item["json"]["n"] for item in code["output"]["items"]] == [1, 2], code
        assert code["output"]["items"][1]["paired"] == [
            {"node": "start", "port": "main", "index": 1}], code
        if policy == "route_error":
            assert step(run, "after")["state"] == "skipped", run
            output = run["output"]["recover"]["items"]
            assert all(item["json"]["recovered"] and item["json"]["error"] for item in output), output
            assert output[0]["paired"] == [{"node": "code", "port": "error", "index": 0}], output
        else:
            output = run["output"]["after"]["items"]
            assert all(item["json"]["ordinary"] and item["json"]["continued"] for item in output), output


def test_converted_branch(base):
    assignments = {"assignments": {"assignments": [{"name": "kept", "type": "string", "value": "yes"}]}}
    nodes = [{"name": "Start", "type": "n8n-nodes-base.manualTrigger", "parameters": {}}]
    nodes.extend({"name": name, "type": "n8n-nodes-base.set", "parameters": assignments}
                 for name in ("Process", "Ordinary", "Recover"))
    nodes[1].update(onError="continueErrorOutput", executeOnce=True, alwaysOutputData=True)
    export = {
        "name": "Imported item settings",
        "nodes": nodes,
        "connections": {
            "Start": {"main": [[{"node": "Process", "index": 0}]]},
            "Process": {"main": [[{"node": "Ordinary", "index": 0}], [{"node": "Recover", "index": 0}]]},
        },
    }
    result = call(base, "/api/integrations/n8n/convert", method="POST", payload={"workflow": export})
    assert result["report"]["valid"], result
    pending = json.dumps(result["report"]["pending"])
    assert "Execute Once" not in pending and "Always Output Data" not in pending, pending
    flow = result["workflow"]
    assert flow["permission_mode"] == "plan" and flow["item_mode"], flow
    process = next(node for node in flow["nodes"] if node["id"] == "process")
    assert process["on_error"] == "route_error", flow
    assert process["execute_once"] and process["always_output_data"], process
    assert {"from": "process", "from_port": "error", "to": "recover", "to_port": "main"} in flow["edges"]
    flow["permission_mode"] = "full_access"
    save(base, flow)
    run = run_to_end(base, flow["id"], {})
    assert step(run, "ordinary")["state"] == "succeeded", run
    assert step(run, "recover")["state"] == "skipped", run


def test_browser(base):
    flow = item_graph("item-settings", [
        {"id": "edit", "kind": "set", "fields": {"saved": True}, "position": {"x": 440, "y": 200}},
    ])
    flow["nodes"][0]["position"] = {"x": 100, "y": 200}
    save(base, flow)
    script = Path(__file__).parent / "e2e" / "phase207_item_settings.cjs"
    subprocess.run(["node", str(script)], check=True, timeout=100,
                   env={**os.environ, "REDDINGTON_PHASE207_BASE": base})


def main():
    browser = "--browser" in sys.argv
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "settings.sqlite") as base:
        if browser:
            test_browser(base)
        else:
            test_item_settings(base)
            test_item_failures(base)
            test_converted_branch(base)
    print(json.dumps({"studio_phase207_item_settings": "browser passed" if browser else "passed"}))


if __name__ == "__main__":
    main()
