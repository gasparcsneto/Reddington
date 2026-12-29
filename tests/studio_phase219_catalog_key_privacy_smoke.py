"""Credential-shaped object keys do not reach passive catalog views."""
import json
import os
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform

OPAQUE = "opaque" + "aB3d" * 8
DATA = {OPAQUE: "top-private", "nested": {OPAQUE: {"child": "nested-private"}},
        "items": [{OPAQUE: "array-private"}], "customer": "Alice"}


def main():
    workflow = chain("p219-catalog", [
        {"id": "produce", "kind": "set", "fields": DATA},
        transform("compose", operation="template", output_field="reply",
                  template="Hello {{$node.produce.customer}}"),
    ])
    workflow["name"] = "Catalog key privacy"
    for index, node in enumerate(workflow["nodes"]):
        node["position"] = {"x": 80 + 280 * index, "y": 160}
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "p219.sqlite") as base:
        save(base, workflow)
        run = run_to_end(base, workflow["id"], DATA)
        assert step(run, "compose")["output"]["reply"] == "Hello Alice", run
        catalog = call(base, f"/api/workflows/{workflow['id']}/nodes/compose/upstream-fields?workspace_id=default")
        encoded = json.dumps(catalog)
        assert not any(word in encoded for word in (OPAQUE, "top-private", "nested-private", "array-private"))
        upstream = next(node for node in catalog["upstream_nodes"] if node["id"] == "produce")
        fields = {field["token"]: field["preview"] for field in upstream["fields"]}
        assert fields["{{$node.produce.customer}}"] == "Alice"
        assert fields["{{$node.produce}}"] == fields["{{$node.produce.nested}}"] == fields["{{$node.produce.items}}"] == "***"
        subprocess.run(
            ["node", str(Path(__file__).resolve().parent / "e2e/phase219_catalog_key_privacy.cjs")],
            check=True, timeout=90, env={**os.environ, "REDDINGTON_CATALOG_KEY_BASE": base,
                                        "REDDINGTON_CATALOG_KEY": OPAQUE},
        )
        thread = call(base, "/api/chat/sessions", method="POST", status=201,
                      payload={"mode": "workflow", "workflow_id": workflow["id"]})
        turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                    payload={"content": "Evaluate"})
        linked = call(base, f"/api/runs/{turn['assistant']['run_id']}")
        assert step(linked, "compose")["output"]["reply"] == "Hello Alice", linked
    print("phase 219 private catalog keys, browser views, graph and linked chat passed")


if __name__ == "__main__":
    main()
