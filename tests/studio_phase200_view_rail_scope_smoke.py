"""Changing Studio views closes only the primary rail overlay."""
import os
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform


def main():
    workflow = chain("p200-view", [
        {"id": "produce", "kind": "set", "fields": {"customer": "Alice"}},
        transform("compose", operation="template", output_field="reply",
                  template="Hello {{$node.produce.customer}}"),
    ])
    workflow["name"] = "View rail review"
    for index, node in enumerate(workflow["nodes"]):
        node["position"] = {"x": 80 + 280 * index, "y": 160}
    with TemporaryDirectory() as tmp:
        with launch(test_binary(), Path(tmp) / "view.sqlite") as base:
            save(base, workflow)
            subprocess.run(
                ["node", str(Path(__file__).resolve().parent / "e2e/phase200_view_rail_scope.cjs")],
                check=True, timeout=90, env={**os.environ, "REDDINGTON_VIEW_RAIL_BASE": base},
            )
            run = run_to_end(base, workflow["id"], {})
            assert step(run, "compose")["output"]["reply"] == "Hello Alice", run
            stored = call(base, "/api/workflows/" + workflow["id"])
            assert stored["revision"] == 1, stored
    print("phase 200 view rail scope browser, graph and linked chat passed")


if __name__ == "__main__":
    main()
