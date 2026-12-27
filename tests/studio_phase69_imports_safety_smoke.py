"""Review fixes: imports that stop halfway, exports a spreadsheet would run, and switches that undo themselves."""
import copy
import http.client
import json
import sqlite3
import sys
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import urlparse

from server_harness import launch, test_binary
from stand_in_model import REPLY, serving
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, step

RETRY = {"max_retries": 0, "backoff_ms": 10}
SRC, DST = "p69-src", "p69-dst"


def scoped(path, workspace):
    return f"{path}{'&' if '?' in path else '?'}workspace_id={workspace}"


def presets(base):
    catalog = call(base, "/api/integrations/mcp-catalog")["presets"]
    filesystem = next(item for item in catalog if item["id"] == "filesystem")
    # No default folder: it used to be `.`, the server's own folder, which holds the database.
    assert filesystem.get("command") is None and filesystem["ready"] is False, filesystem
    assert "never the folder that holds the Reddington database" in filesystem["notes"], filesystem
    refused = call(base, "/api/integrations/mcp-catalog/filesystem/install", method="POST", status=400, payload={})
    assert "send `endpoint` or `command`" in json.dumps(refused), refused
    assert not any(item["id"] == "filesystem" for item in call(base, "/api/mcp-connectors"))


def bundle_import(base, model):
    for workspace in (SRC, DST):
        call(base, "/api/workspaces", method="POST", status=201, payload={"id": workspace, "name": workspace})
    call(base, "/api/model-providers", method="POST", status=201, payload={
        "id": "p69-model", "name": "p69", "kind": "openai_compatible", "classification": "standard",
        "locality": "local", "model_id": "stand-in", "base_url": model, "enabled": True})
    call(base, "/api/variables", method="POST", status=201, payload={
        "id": "p69-region-src", "workspace_id": SRC, "key": "REGION", "value": "south", "description": ""})
    child = chain("p69-child", [{"id": "mark", "kind": "set", "fields": {"from": "child"}}])
    parent = chain("p69-parent", [{"id": "call", "kind": "subworkflow", "retry": RETRY,
                                   "subworkflow": {"workflow_id": "p69-child", "max_depth": 2}}])
    parent["error_workflow_id"] = "p69-child"
    for workflow in (child, parent):
        call(base, scoped("/api/workflows", SRC), method="POST", status=201,
             payload={"workflow": workflow, "expected_revision": None})
    call(base, scoped("/api/prompts", SRC), method="POST", status=201, payload={
        "id": "p69-prompt", "workspace_id": SRC, "name": "P69", "description": "", "system_prompt": "Be brief.",
        "user_template": "{{topic}}", "variables": ["topic"], "tags": []})
    bundle = call(base, f"/api/workspaces/{SRC}/bundle")
    assert {item["id"] for item in bundle["workflows"]} == {"p69-child", "p69-parent"}, bundle["workflows"]

    def bring(payload, status=200):
        return call(base, f"/api/workspaces/{DST}/bundle/import", method="POST", status=status, payload=payload)

    # A bundle with one part the server refuses writes nothing. The parts are written one after
    # another, and the refusal used to come after the first ones were in.
    broken = copy.deepcopy(bundle)
    broken["eval_suites"] = [{
        "id": "p69-suite", "workspace_id": SRC, "name": "Suite", "description": "", "prompt_template_id": "p69-prompt",
        "target_provider_ids": ["p69-nowhere"], "created_at": 1, "updated_at": 1,
        "cases": [{"id": "one", "name": "One", "variables": {"topic": "x"}, "assertions": {"contains": ["x"]}}]}]
    refused = bring({"bundle": broken, "mode": "overwrite", "dry_run": False}, status=400)
    assert "p69-nowhere" in json.dumps(refused) and "neither in the bundle nor registered" in json.dumps(refused), refused
    assert call(base, scoped("/api/prompts", DST)) == [] or not any(
        item["id"].startswith("p69-prompt") for item in call(base, scoped("/api/prompts", DST))), "a prompt was imported"
    assert call(base, scoped("/api/variables", DST)) == [], "a variable was imported"
    assert not any(item["id"].startswith("p69-") for item in call(base, scoped("/api/workflows", DST))), "a workflow came in"

    # The workspace already holds the key under another id: the bundle's variable is that one.
    call(base, "/api/variables", method="POST", status=201, payload={
        "id": "p69-region-dst", "workspace_id": DST, "key": "REGION", "value": "north", "description": ""})
    done = bring({"bundle": bundle, "mode": "overwrite", "dry_run": False})
    assert done["updated"].get("variables") == 1 and "variables" not in done["created"], done
    held = call(base, scoped("/api/variables", DST))
    assert [(item["id"], item["key"], item["value"]) for item in held] == [("p69-region-dst", "REGION", "south")], held

    # Both workflow ids belong to the other workspace, so both come in under new ids, and the
    # parent calls the new child. It used to keep calling the other workspace's workflow.
    assert done["created"].get("workflows") == 2, done
    parent_in = call(base, "/api/workflows/p69-parent-2")["workflow"]
    node = next(item for item in parent_in["nodes"] if item["id"] == "call")
    assert node["subworkflow"]["workflow_id"] == "p69-child-2", node
    assert parent_in["error_workflow_id"] == "p69-child-2", parent_in
    assert any("now point at their new ids" in warning for warning in done["warnings"]), done["warnings"]
    run = run_to_end(base, "p69-parent-2", {})
    assert run["state"] == "succeeded" and step(run, "call")["output"]["from"] == "child", run


def csv_export(base):
    table = call(base, scoped("/api/tables", SRC), method="POST", status=201, payload={
        "workspace_id": SRC, "name": "p69_leads",
        "columns": [{"name": "id", "type": "string"}, {"name": "note", "type": "string"}]})
    for row in ({"id": "customer-7", "note": "=HYPERLINK(\"http://evil.example\",\"open\")"},
                {"id": "customer-8", "note": "@SUM(A1)"}, {"id": "customer-9", "note": "-12.5"}):
        call(base, f"/api/tables/{table['id']}/rows", method="POST", status=201, payload={"row": row})
    target = urlparse(base)
    connection = http.client.HTTPConnection(target.hostname, target.port, timeout=20)
    connection.request("GET", f"/api/tables/{table['id']}/rows?format=csv")
    lines = connection.getresponse().read().decode().splitlines()
    connection.close()
    assert lines[0] == "id,row_key,id (column),note", lines
    body = "\n".join(lines[1:])
    # The column called `id` is in the file; it used to be replaced by the row's own id.
    assert all(f",customer-{n}," in body for n in (7, 8, 9)), body
    # A spreadsheet opens formulas as text; a plain number stays a number.
    assert "\"'=HYPERLINK(" in body and ",'@SUM(A1)" in body and ",-12.5" in body, body


def skills(base):
    call(base, "/api/studio-skills", method="POST", status=201,
         payload={"id": "p69-skill", "name": "P69", "prompt_template": "First text."})
    call(base, "/api/studio-skills/p69-skill", method="PUT",
         payload={"name": "P69", "description": "", "prompt_template": "Second text.", "tags": [],
                  "allowed_tool_ids": [], "enabled": True})
    versions = call(base, "/api/studio-skills/p69-skill/versions")["versions"]
    assert [item["version"] for item in versions] == [2, 1], versions
    # A person turns the skill off. Rolling it back restores the text and leaves it off.
    call(base, "/api/studio-skills/p69-skill/disable", method="POST", payload={})
    rolled = call(base, "/api/studio-skills/p69-skill/rollback", method="POST", payload={"version": 1})
    assert rolled["skill"]["prompt_template"] == "First text." and rolled["skill"]["enabled"] is False, rolled
    # Deleted with its history: a new skill under the same id starts from nothing.
    call(base, "/api/studio-skills/p69-skill", method="DELETE", status=204)
    call(base, "/api/studio-skills", method="POST", status=201,
         payload={"id": "p69-skill", "name": "P69 again", "prompt_template": "Unrelated."})
    fresh = call(base, "/api/studio-skills/p69-skill/versions")["versions"]
    assert [item["version"] for item in fresh] == [1] and fresh[0]["snapshot"]["prompt_template"] == "Unrelated.", fresh


def local_llama_agent(base, model):
    # A local llama provider with its own address (what discovery registers). The agent calls it;
    # it used to answer with a stand-in text because only the port variable was looked at.
    call(base, "/api/model-providers", method="POST", status=201, payload={
        "id": "p69-llama", "name": "p69 llama", "kind": "llama_local", "classification": "abliterated",
        "locality": "local", "model_id": "stand-in", "base_url": model, "enabled": True})
    agent = {"id": "ask", "kind": "agent", "retry": RETRY,
             "agent": {"provider_id": "p69-llama", "prompt": "Answer the input.", "output_field": "reply"}}
    call(base, "/api/workflows", method="POST", status=201,
         payload={"workflow": chain("p69-agent", [agent]), "expected_revision": None})
    run = run_to_end(base, "p69-agent", {"question": "anything"})
    output = step(run, "ask")["output"]
    assert run["state"] == "succeeded" and output["reply"] == REPLY and "simulated" not in output, output


def eval_suite(base):
    call(base, "/api/evals/suites", method="POST", status=201, payload={
        "id": "p69-evals", "name": "P69", "description": "", "target_provider_ids": ["p69-model"],
        "cases": [{"id": f"case-{n}", "name": f"Case {n}", "input": "SLOW please", "assertions": {"contains": ["answer"]}}
                  for n in range(3)]})


def abandoned_eval_run(base):
    """Starts a run and hangs up. The run finishes all the same."""
    eval_suite(base)
    target = urlparse(base)
    connection = http.client.HTTPConnection(target.hostname, target.port, timeout=20)
    connection.request("POST", "/api/evals/suites/p69-evals/run", b"{}", {"Content-Type": "application/json"})
    time.sleep(0.4)
    connection.close()
    deadline = time.time() + 30
    while time.time() < deadline:
        runs = call(base, "/api/evals/runs?suite_id=p69-evals")
        if runs and runs[0]["status"] != "running":
            break
        time.sleep(0.3)
    assert runs and runs[0]["status"] == "completed" and len(runs[0]["results"]) == 3, runs
    return runs[0]["id"]


def main():
    with serving(delay=0.5) as model, TemporaryDirectory() as tmp:
        database = Path(tmp) / "imports.sqlite"
        with launch(test_binary(), database) as base:
            presets(base)
            bundle_import(base, model)
            csv_export(base)
            skills(base)
            local_llama_agent(base, model)
            finished = abandoned_eval_run(base)
        # A run left "running" by a server that is gone is closed when the next one starts.
        with sqlite3.connect(database) as db:
            summary = json.dumps({"suite_id": "p69-evals", "workspace_id": "default", "providers": [],
                                  "cases": 0, "passed": 0, "failed": 0})
            db.execute("INSERT INTO eval_runs(id,suite_id,workspace_id,status,summary_json,results_json,created_at,completed_at)"
                       " VALUES('p69-orphan','p69-evals','default','running',?,'[]',1,NULL)", (summary,))
        with launch(test_binary(), database) as base:
            runs = {item["id"]: item for item in call(base, "/api/evals/runs?suite_id=p69-evals")}
            assert runs["p69-orphan"]["status"] == "failed" and runs["p69-orphan"]["completed_at"], runs["p69-orphan"]
            assert runs[finished]["status"] == "completed", runs[finished]
        assert sqlite3.connect(database).execute("pragma user_version").fetchone()[0] == 66
    print(json.dumps({"studio_phase69_imports_safety": "passed"}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
