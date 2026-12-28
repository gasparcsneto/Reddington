"""Reject ambiguous exports before preview/save; preserve graph and linked chat."""
import json
import os
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, run_to_end, save, step
from studio_phase61_n8n_convert_smoke import n8n, wires

PATH = "/api/integrations/n8n/convert"
SOURCE = {"name": "Phase 211", "nodes": [
    n8n("manualTrigger", "Start", {}),
    n8n("set", "Answer", {"assignments": {"assignments": [
        {"name": "answer", "value": "phase211-answer", "type": "string"}]}})],
    "connections": wires(("Start", [["Answer"]]))}
VALID = json.dumps(SOURCE)
INVALID = VALID[:-1] + ', "private-label": true, "private-label": false}'


def raw_refusal(base, body):
    request = Request(base + PATH, body.encode(),
                      {"Content-Type": "application/json"}, method="POST")
    try:
        with urlopen(request, timeout=20) as response:
            raise AssertionError(("unexpected success", response.status))
    except HTTPError as error:
        assert error.code == 400, error.code
        result = json.loads(error.read())
        assert "duplicate JSON object key" in result["message"], result
        assert "private-label" not in result["message"], result


def main():
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "p211.sqlite") as base:
        for do_save in (False, True):
            for bad in (INVALID, VALID.replace('"name": "Answer"', '"name": "Other", "\\u006eame": "Answer"')):
                reply = call(base, PATH, method="POST", status=400,
                             payload={"workflow": bad, "save": do_save, "workflow_id": "p211-refused"})
                assert "duplicate JSON object key" in reply["message"], reply
                assert "private-label" not in reply["message"], reply
                raw_refusal(base, '{"workflow":' + bad + ', "save":' + json.dumps(do_save)
                            + ', "workflow_id":"p211-refused"}')
            raw_refusal(base, '{"workflow":' + VALID + ', "save":true, "save":false}')
        call(base, "/api/workflows/p211-refused", status=404)
        call(base, "/api/workflows/phase-211", status=404)
        a = call(base, PATH, method="POST", payload={"workflow": SOURCE})
        b = call(base, PATH, method="POST", payload={"workflow": VALID})
        c = call(base, PATH, method="POST", payload=SOURCE)
        assert a == b == c and a["report"]["valid"], a
        subprocess.run(
            ["node", str(Path(__file__).resolve().parent / "e2e/phase211_n8n_json_source.cjs")],
            env={**os.environ, "REDDINGTON_N8N_JSON_SOURCE": json.dumps({
                "base": base, "valid": VALID, "invalid": INVALID})},
            timeout=90, check=True)
        accepted = call(base, PATH, method="POST",
                        payload={"workflow": VALID, "save": True, "workflow_id": "p211-import"})
        assert accepted["saved"]["workflow_id"] == "p211-import", accepted
        workflow = call(base, "/api/workflows/p211-import")["workflow"]
        assert workflow["permission_mode"] == "plan"
        workflow["permission_mode"] = "full_access"
        workflow["id"] = "p211-run"
        save(base, workflow)
        run = run_to_end(base, "p211-run", {})
        assert run["state"] == "succeeded", run
        assert step(run, "answer")["output"]["answer"] == "phase211-answer"
        thread = call(base, "/api/chat/sessions", method="POST", status=201,
                      payload={"mode": "workflow", "workflow_id": "p211-run", "title": "Converted action"})
        turn = call(base, f"/api/chat/sessions/{thread['id']}/messages",
                    method="POST", payload={"content": "Answer"})
        linked = call(base, f"/api/runs/{turn['assistant']['run_id']}")
        assert linked["state"] == "succeeded", linked
        assert step(linked, "answer")["output"]["answer"] == "phase211-answer"
    print("phase 211 raw n8n export rejection and graph/chat conversion passed")


if __name__ == "__main__":
    main()
