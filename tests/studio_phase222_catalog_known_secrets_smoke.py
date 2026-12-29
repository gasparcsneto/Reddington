"""Passive catalog never repeats known sensitive legacy variable values."""
import json
import sqlite3
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform

LEGACY = "buried-value"
DATA = {"customer": "Alice", LEGACY: "private-key-field", "plain": "prefix " + LEGACY,
        "partial": "x" * 155 + LEGACY, "nested": {"other": LEGACY},
        "items": [{LEGACY: "private-array-field"}]}


def main():
    with TemporaryDirectory() as folder:
        database = Path(folder) / "p222.sqlite"
        with launch(test_binary(), database) as base:
            # Simulate pre-validation data; the public variable API would refuse
            # a new variable with a secret-bearing name.
            with sqlite3.connect(database) as conn:
                conn.executemany(
                    "INSERT INTO workspace_variables(id,workspace_id,key,value,description,created_at,updated_at) "
                    "VALUES (?,'default',?,?, '',1,1)",
                    [("legacy-value", "LEGACY_SECRET", LEGACY),
                     ("legacy-copy", "ORDINARY_LABEL", "prefix " + LEGACY)],
                )
            workflow = chain("p222-catalog", [
                {"id": "produce", "kind": "set", "fields": DATA},
                transform("compose", operation="template", output_field="reply",
                          template="Hello {{$node.produce.customer}}"),
            ])
            save(base, workflow)
            run = run_to_end(base, workflow["id"], DATA)
            assert step(run, "compose")["output"]["reply"] == "Hello Alice", run
            catalog = call(base, "/api/workflows/p222-catalog/nodes/compose/upstream-fields?workspace_id=default")
            encoded = json.dumps(catalog)
            assert LEGACY not in encoded and "private-key-field" not in encoded and "private-array-field" not in encoded
            variables = {item["key"]: item for item in catalog["workspace_variables"]}
            assert variables["LEGACY_SECRET"]["preview"] == variables["ORDINARY_LABEL"]["preview"] == "***"
            upstream = next(node for node in catalog["upstream_nodes"] if node["id"] == "produce")
            fields = {field["token"]: field["preview"] for field in upstream["fields"]}
            assert fields["{{$node.produce.customer}}"] == "Alice"
            for key in ("plain", "partial", "nested", "items"):
                assert fields["{{$node.produce." + key + "}}"] == "***"
            for source in ("trigger", "input"):
                previews = {field["path"]: field["preview"] for field in catalog[source]}
                assert previews[source + ".partial"] == "***"
            thread = call(base, "/api/chat/sessions", method="POST", status=201,
                          payload={"mode": "workflow", "workflow_id": workflow["id"]})
            turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                        payload={"content": "Evaluate"})
            linked = call(base, f"/api/runs/{turn['assistant']['run_id']}")
            assert step(linked, "compose")["output"]["reply"] == "Hello Alice", linked
    print("phase 222 known catalog value masking, graph and linked chat passed")


if __name__ == "__main__":
    main()
