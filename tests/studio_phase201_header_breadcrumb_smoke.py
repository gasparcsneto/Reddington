"""Long workspace and workflow names share the header without overlap or data loss."""
import os
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, step, transform


def main():
    workflow = chain("p201-header", [
        transform("compose", operation="template", output_field="reply", template="Header regression"),
    ])
    workflow["name"] = "Workflow " + "W" * 111
    with TemporaryDirectory() as tmp:
        with launch(test_binary(), Path(tmp) / "header.sqlite") as base:
            call(base, "/api/workspaces", method="POST", status=201,
                 payload={"id": "p201-workspace", "name": "Workspace " + "L" * 110})
            call(base, "/api/workflows?workspace_id=p201-workspace", method="POST", status=201,
                 payload={"workflow": workflow, "expected_revision": None})
            subprocess.run(
                ["node", str(Path(__file__).resolve().parent / "e2e/phase201_header_breadcrumb.cjs")],
                check=True, timeout=90, env={**os.environ, "REDDINGTON_HEADER_BASE": base,
                                            "REDDINGTON_HEADER_NAME": workflow["name"]},
            )
            view = call(base, "/api/workflows/" + workflow["id"])
            assert view["workflow"]["name"] == "Renamed " + "R" * 112, view
            run = run_to_end(base, workflow["id"], {})
            assert run["state"] == "succeeded" and step(run, "compose")["output"]["reply"] == "Header regression"
            thread = call(base, "/api/chat/sessions?workspace_id=p201-workspace", method="POST", status=201,
                          payload={"mode": "workflow", "workflow_id": workflow["id"], "title": "Header regression"})
            turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                        payload={"content": "Run saved workflow"})
            linked = call(base, f"/api/runs/{turn['assistant']['run_id']}")
            assert linked["state"] == "succeeded"
            assert step(linked, "compose")["output"]["reply"] == "Header regression"
    print("phase 201 long breadcrumb browser, graph and linked chat passed")


if __name__ == "__main__":
    main()
