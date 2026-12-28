"""Copy pinned nodes without observed data; scrub accessed legacy clipboard entries."""
import os
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step


def check_run(run):
    assert run["state"] == "succeeded", run["state"]
    assert set(item["node_id"] for item in run["steps"]) == {
        "start", "entry", "alpha", "beta", "omega", "alpha-copy", "step-6",
    }
    assert step(run, "alpha")["output"]["a"] == 99
    assert step(run, "omega")["output"]["kept"] is True
    assert step(run, "alpha-copy")["output"]["a"] == 1
    assert step(run, "step-6")["output"]["a"] == 1


def main():
    with TemporaryDirectory() as folder:
        with launch(test_binary(), Path(folder) / "p168.sqlite") as base:
            doc = chain("p168-chain", [
                {"id": "entry", "kind": "set", "fields": {"entry": True}},
                {"id": "alpha", "kind": "set", "fields": {"a": 1},
                 "pin_enabled": True, "pinned_output": {"a": 99}},
                {"id": "beta", "kind": "wait", "wait_ms": 1},
                {"id": "omega", "kind": "set", "fields": {"kept": True}},
            ], schema=26)
            doc["name"] = "Clipboard privacy"
            for index, node in enumerate(doc["nodes"]):
                node["position"] = {"x": 60 + 200 * index, "y": 160}
            save(base, doc)
            subprocess.run(["node", str(Path(__file__).with_name("e2e") / "phase168_clipboard_privacy.cjs")],
                           env={**os.environ, "REDDINGTON_CLIPBOARD_PRIVACY_BASE": base},
                           check=True, timeout=90)
            check_run(run_to_end(base, doc["id"], {}))
            thread = call(base, "/api/chat/sessions", method="POST", status=201, payload={
                "mode": "workflow", "workflow_id": doc["id"], "title": "Copied graph",
            })
            turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                        payload={"content": "Run all branches"})
            check_run(call(base, f"/api/runs/{turn['assistant']['run_id']}"))
    print("Phase 168-R: single-node configuration copy, legacy clipboard fence, saved graph and linked chat passed")


if __name__ == "__main__":
    main()
