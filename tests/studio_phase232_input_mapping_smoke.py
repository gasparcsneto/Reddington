"""Map real upstream values from the Studio input pane and execute the saved graph."""

import argparse
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform


WORKFLOW = "p232-input-mapping"
NAME = "{{$node.sample.customer.name}}"
SKU = "{{$node.sample.items.0.sku}}"
TEMPLATE = NAME + " / " + SKU
DATA = {"customer": {"name": "Ada"}, "items": [{"sku": "cedar"}],
        "literal.dot": "ambiguous", "private": {"password": "opaque example"}}


def check(base, browser):
    workflow = chain(WORKFLOW, [
        {"id": "sample", "kind": "set", "fields": DATA},
        transform("compose", operation="template", output_field="reply", template="Initial" if browser else TEMPLATE),
    ])
    for index, node in enumerate(workflow["nodes"]):
        node["position"] = {"x": 100 + 320 * index, "y": 180}
    save(base, workflow)
    assert run_to_end(base, WORKFLOW, {"intake": "initial trigger value"})["state"] == "succeeded"
    catalog = call(base, f"/api/workflows/{WORKFLOW}/nodes/compose/upstream-fields")
    fields = next(node["fields"] for node in catalog["upstream_nodes"] if node["id"] == "sample")
    by_token = {field["token"]: field["preview"] for field in fields}
    assert by_token[NAME] == "Ada" and by_token[SKU] == "cedar", fields
    assert by_token["{{$node.sample.private.password}}"] == "***", fields
    assert "opaque example" not in json.dumps(catalog) and "{{$node.sample.literal.dot}}" not in by_token
    assert any(field["token"] == "{{input.intake}}" for field in catalog["input"])

    if browser:
        script = Path(__file__).parent / "e2e" / "phase232_input_mapping.cjs"
        subprocess.run(["node", str(script)], check=True, timeout=100,
                       env={**os.environ, "REDDINGTON_PHASE232_BASE": base})

    canvas = run_to_end(base, WORKFLOW, {})
    session = call(base, "/api/chat/sessions", method="POST", status=201, payload={
        "mode": "workflow", "workflow_id": WORKFLOW, "title": "Mapped input",
    })
    turn = call(base, f"/api/chat/sessions/{session['id']}/messages", method="POST",
                payload={"content": "Use the mapped fields."})
    chat = call(base, f"/api/runs/{turn['assistant']['run_id']}")
    for run in (canvas, chat):
        assert run["state"] == "succeeded" and step(run, "compose")["output"]["reply"] == "Ada / cedar", run


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--browser", action="store_true")
    args = parser.parse_args()
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "input.sqlite") as base:
        check(base, args.browser)
    print(json.dumps({"studio_phase232_input_mapping": "passed", "browser": args.browser}))


if __name__ == "__main__":
    main()
