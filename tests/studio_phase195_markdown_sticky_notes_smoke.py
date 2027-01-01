"""Save legacy and Markdown workflow notes through the running Studio."""

import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase175_wait_resume_smoke import ended, start
from studio_phase52_run_ceilings_smoke import call, chain, save

WORKFLOW = "phase195-notes"
LEGACY = {"id": "note-1", "kind": "sticky", "title": "Shipping note", "body": "**Still plain**",
          "color": "amber", "x": 70, "y": 210, "width": 275, "height": 220}
MARKDOWN = "# Shipping\n**Ready** with `checks` and *review*.\n- One\n- Two\n<em>shown as text</em>"
POSITIONS = {
    "start": {"x": 70, "y": 100},
    "pack": {"x": 390, "y": 110},
    "review": {"x": 550, "y": 180},
    "done": {"x": 800, "y": 120},
}


def main():
    binary = test_binary()
    with TemporaryDirectory() as folder, launch(binary, Path(folder) / "notes.sqlite") as base:
        workflow = chain(WORKFLOW, [
            {"id": step, "kind": "set", "fields": {step: True}} for step in ("pack", "review", "done")
        ])
        for node in workflow["nodes"]:
            node["position"] = POSITIONS[node["id"]]
        workflow["schema_version"] = 19
        workflow["annotations"] = [LEGACY]
        revision = save(base, workflow)
        assert revision["workflow"]["annotations"] == [LEGACY], revision
        if "--browser" in sys.argv:
            config = {"base": base, "workflow": WORKFLOW, "body": MARKDOWN, "positions": POSITIONS}
            subprocess.run(["node", str(Path(__file__).parent / "e2e" / "phase195_markdown_sticky_notes.cjs")],
                           check=True, timeout=65, env={**os.environ, "REDDINGTON_PHASE195": json.dumps(config)})
            run = ended(base, start(base, WORKFLOW))
            assert run["state"] == "succeeded", run
            outputs = {step["node_id"]: step["output"] for step in run["steps"]}
            assert outputs["pack"]["pack"] and outputs["review"]["review"] and outputs["done"]["done"], outputs
        else:
            markdown = {**LEGACY, "format": "markdown", "body": MARKDOWN, "color": "teal"}
            workflow["annotations"] = [markdown]
            second = save(base, workflow, expected_revision=revision["revision"])
            assert second["workflow"]["annotations"] == [markdown], second
            workflow["annotations"] = [{**markdown, "format": "html"}]
            save(base, workflow, expected_revision=second["revision"], status=422)
            workflow["annotations"] = [{**markdown, "color": "arbitrary"}]
            save(base, workflow, expected_revision=second["revision"], status=422)
            stored = call(base, f"/api/workflows/{WORKFLOW}")
            assert stored["revision"] == second["revision"] and stored["workflow"]["annotations"] == [markdown], stored
    print(json.dumps({"studio_phase195_markdown_sticky_notes": "passed", "browser": "--browser" in sys.argv}))


if __name__ == "__main__":
    main()
