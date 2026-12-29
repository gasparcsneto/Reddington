"""Fit the graph around visible overlays without changing saved positions."""
import os
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform


def main():
    workflow = chain("p199-fit", [
        {"id": "produce", "kind": "set", "fields": {"customer": "Alice"}},
        transform("compose", operation="template", output_field="reply",
                  template="Hello {{$node.produce.customer}}"),
    ])
    workflow["name"] = "Fit canvas review"
    for index, node in enumerate(workflow["nodes"]):
        node["position"] = {"x": 80, "y": 60 + 240 * index}
    with TemporaryDirectory() as tmp:
        with launch(test_binary(), Path(tmp) / "fit.sqlite") as base:
            save(base, workflow)
            subprocess.run(
                ["node", str(Path(__file__).resolve().parent / "e2e/phase199_fit_canvas_overlays.cjs")],
                check=True, timeout=90, env={**os.environ, "REDDINGTON_FIT_CANVAS_BASE": base},
            )
            stored = call(base, "/api/workflows/" + workflow["id"])
            assert [node["position"] for node in stored["workflow"]["nodes"]] == [
                node["position"] for node in workflow["nodes"]
            ], stored
            run = run_to_end(base, workflow["id"], {})
            assert step(run, "compose")["output"]["reply"] == "Hello Alice", run
            thread = call(base, "/api/chat/sessions", method="POST", status=201,
                          payload={"mode": "workflow", "workflow_id": workflow["id"]})
            turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                        payload={"content": "Evaluate"})
            linked = call(base, f"/api/runs/{turn['assistant']['run_id']}")
            assert step(linked, "compose")["output"]["reply"] == "Hello Alice", linked
    print("phase 199 fit canvas overlays browser, graph and linked chat passed")


if __name__ == "__main__":
    main()
