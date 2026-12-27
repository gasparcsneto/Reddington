"""Map upstream data by native browser drag, then run the saved template."""
import os
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import chain, run_to_end, save, step, transform


def main():
    workflow = chain("p109-map", [
        {"id": "produce", "kind": "set", "fields": {"customer": "Alice"}},
        transform("compose", operation="template", output_field="reply", template="Initial"),
    ])
    workflow["name"] = "Mapping review"
    for index, node in enumerate(workflow["nodes"]):
        node["position"] = {"x": 80 + 280 * index, "y": 160}
    with TemporaryDirectory() as tmp:
        with launch(test_binary(), Path(tmp) / "mapping.sqlite") as base:
            save(base, workflow)
            first = run_to_end(base, workflow["id"], {})
            assert first["state"] == "succeeded", first
            subprocess.run(
                ["node", str(Path(__file__).resolve().parent / "e2e" / "phase109_drag_mapping.cjs")],
                check=True, timeout=90, env={**os.environ, "REDDINGTON_MAPPING_BASE": base},
            )
            second = run_to_end(base, workflow["id"], {})
            assert second["state"] == "succeeded", second
            assert step(second, "compose")["output"]["reply"] == "Hello Alice", second


if __name__ == "__main__":
    main()
