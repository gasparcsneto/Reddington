"""Stale expression previews cannot replace current or closed inspector text."""
import os
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform


def main():
    workflow = chain("p197-preview", [
        {"id": "produce", "kind": "set", "fields": {"customer": "Alice"}},
        transform("compose", operation="template", output_field="reply", template="Initial"),
    ])
    workflow["name"] = "Preview scope review"
    for index, node in enumerate(workflow["nodes"]):
        node["position"] = {"x": 80 + 280 * index, "y": 160}
    with TemporaryDirectory() as tmp:
        with launch(test_binary(), Path(tmp) / "preview.sqlite") as base:
            save(base, workflow)
            run_to_end(base, workflow["id"], {})
            subprocess.run(
                ["node", str(Path(__file__).resolve().parent / "e2e/phase197_expression_preview_scope.cjs")],
                check=True, timeout=90, env={**os.environ, "REDDINGTON_PREVIEW_SCOPE_BASE": base},
            )
            run = run_to_end(base, workflow["id"], {})
            assert step(run, "compose")["output"]["reply"] == "Hello Alice", run
            thread = call(base, "/api/chat/sessions", method="POST", status=201,
                          payload={"mode": "workflow", "workflow_id": workflow["id"]})
            turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                        payload={"content": "Evaluate"})
            linked = call(base, f"/api/runs/{turn['assistant']['run_id']}")
            assert step(linked, "compose")["output"]["reply"] == "Hello Alice", linked
    print("phase 197 expression preview scope browser, graph and linked chat passed")


if __name__ == "__main__":
    main()
