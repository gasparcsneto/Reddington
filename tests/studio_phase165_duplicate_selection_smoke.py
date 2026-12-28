"""Duplicate a static chain twice in the real editor, undo, and run the retained branches."""
import os
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save
from studio_phase164_copy_selection_smoke import check_run


def main():
    with TemporaryDirectory() as folder:
        with launch(test_binary(), Path(folder) / "p165.sqlite") as base:
            doc = chain("p165-chain", [
                {"id": "entry", "kind": "set", "fields": {"entry": True}},
                {"id": "alpha", "kind": "set", "fields": {"a": 1},
                 "pin_enabled": True, "pinned_output": {"a": 99}},
                {"id": "beta", "kind": "wait", "wait_ms": 1},
                {"id": "omega", "kind": "set", "fields": {"kept": True}},
            ], schema=26)
            doc["name"] = "Duplicate linear selection"
            for index, node in enumerate(doc["nodes"]):
                node["position"] = {"x": 60 + 200 * index, "y": 160}
            save(base, doc)
            subprocess.run(["node", str(Path(__file__).with_name("e2e") / "phase165_duplicate_selection.cjs")],
                           env={**os.environ, "REDDINGTON_DUPLICATE_SELECTION_BASE": base},
                           check=True, timeout=90)
            check_run(run_to_end(base, doc["id"], {}))
            thread = call(base, "/api/chat/sessions", method="POST", status=201, payload={
                "mode": "workflow", "workflow_id": doc["id"], "title": "Copied graph",
            })
            turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                        payload={"content": "Run both branches"})
            check_run(call(base, f"/api/runs/{turn['assistant']['run_id']}"))
    print("Phase 165-R: static group duplication, preserved clipboard, unique IDs, undo, saved graph and linked chat passed")


if __name__ == "__main__":
    main()
