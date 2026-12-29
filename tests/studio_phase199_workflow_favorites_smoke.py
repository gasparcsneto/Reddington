"""Exercise browser-local workflow favorites with real workspace catalogs."""

import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase52_run_ceilings_smoke import call, chain

OTHER = "p199-other"


def main():
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "favorites.sqlite") as base:
        call(base, "/api/workspaces", method="POST", status=201, payload={"id": OTHER, "name": "Other workspace"})
        for wf_id, name, workspace in (
            ("p199-a", "Alpha workflow", "default"),
            ("p199-b", "Beta workflow", "default"),
            ("p199-other-a", "Other workflow", OTHER),
        ):
            doc = chain(wf_id, [{"id": "output", "kind": "set", "fields": {"reply": name}}])
            doc["name"] = name
            call(base, f"/api/workflows?workspace_id={workspace}", method="POST", status=201,
                 payload={"workflow": doc})

        def catalog(workspace):
            return call(base, f"/api/workflows?workspace_id={workspace}")

        before = {workspace: catalog(workspace) for workspace in ("default", OTHER)}
        assert {row["id"] for row in before["default"]} == {"p199-a", "p199-b"}
        assert {row["id"] for row in before[OTHER]} == {"p199-other-a"}
        if "--browser" in sys.argv:
            script = Path(__file__).parent / "e2e" / "phase199_workflow_favorites.cjs"
            subprocess.run(["node", str(script)], check=True, timeout=100,
                           env={**os.environ, "REDDINGTON_PHASE199_BASE": base})
        assert {workspace: catalog(workspace) for workspace in ("default", OTHER)} == before
    print(json.dumps({"studio_phase199_workflow_favorites": "browser passed" if "--browser" in sys.argv else "passed"}))


if __name__ == "__main__":
    main()
