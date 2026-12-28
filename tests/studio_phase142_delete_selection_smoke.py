"""Delete a selected linear chain in the real editor, then run the saved graph and linked chat."""
import os
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step


def main():
    with TemporaryDirectory() as folder:
        with launch(test_binary(), Path(folder) / "p142.sqlite") as base:
            doc = chain("p142-chain", [
                {"id": "alpha", "kind": "set", "fields": {"a": 1}},
                {"id": "beta", "kind": "set", "fields": {"b": 2}},
                {"id": "omega", "kind": "set", "fields": {"kept": True}},
            ], schema=26)
            doc["name"] = "Delete linear selection"
            for index, node in enumerate(doc["nodes"]):
                node["position"] = {"x": 60 + 240 * index, "y": 160}
            save(base, doc)
            subprocess.run(["node", str(Path(__file__).with_name("e2e") / "phase142_delete_selection.cjs")],
                           env={**os.environ, "REDDINGTON_DELETE_SELECTION_BASE": base},
                           check=True, timeout=90)
            run = run_to_end(base, doc["id"], {})
            assert run["state"] == "succeeded", run
            assert set(item["node_id"] for item in run["steps"]) == {"start", "omega"}
            assert step(run, "omega")["output"]["kept"] is True
            thread = call(base, "/api/chat/sessions", method="POST", status=201, payload={
                "mode": "workflow", "workflow_id": doc["id"], "title": "Contracted graph",
            })
            turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                        payload={"content": "Run the edited graph"})
            run = call(base, f"/api/runs/{turn['assistant']['run_id']}")
            assert set(item["node_id"] for item in run["steps"]) == {"start", "omega"}
            assert step(run, "omega")["output"]["kept"] is True
    print("Phase 142: selected chain deletion, undo, saved graph and linked chat passed")


if __name__ == "__main__":
    main()
